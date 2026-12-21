use std::{
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;
use embedded_graphics::{pixelcolor::Rgb565, prelude::*};
use embedded_graphics_simulator::{
    OutputSettingsBuilder, SimulatorDisplay, SimulatorEvent, Window,
};
use rusty_radar_graphics::{Airport, RadarScale, Runway};
use serde::Deserialize;

pub mod simcraft;

#[derive(Deserialize)]
struct PositionOffset {
    x: f64,
    y: f64,
}

#[derive(Deserialize)]
struct RawAPIArcraft {
    position_offset: PositionOffset,
    track: Option<f64>,
    label: String,
}

#[derive(Deserialize)]
struct ApiAirport {
    icao: String,
    position_offset: PositionOffset,
    runways: Vec<ApiRunway>,
}

#[derive(Deserialize)]
struct ApiRunway {
    start: PositionOffset,
    end: PositionOffset,
    start_ident: String,
    end_ident: String,
}

impl ApiRunway {
    fn to_runway(&self) -> Runway<'_> {
        Runway::new(
            (self.start.x as f32, self.start.y as f32),
            (self.end.x as f32, self.end.y as f32),
            &self.start_ident,
            &self.end_ident,
        )
    }
}

fn fetch_airport(client: &reqwest::blocking::Client) -> Result<Option<ApiAirport>, reqwest::Error> {
    client
        .get("http://127.0.0.1:3000/api/airports")
        .timeout(Duration::from_secs(1))
        .send()?
        .error_for_status()?
        .json()
}

fn fetch_aircraft(
    client: &reqwest::blocking::Client,
    url: &str,
) -> Result<Vec<RawAPIArcraft>, reqwest::Error> {
    let resp = client.get(url).send()?.error_for_status()?;
    resp.json::<Vec<RawAPIArcraft>>()
}

fn track_to_heading(track: f64) -> Option<f32> {
    if !track.is_finite() {
        return None;
    }
    let deg = track.rem_euclid(360.0).round() as f32;
    Some(deg % 360.0)
}

fn main() -> Result<(), core::convert::Infallible> {
    let mut display = SimulatorDisplay::<Rgb565>::new(Size::new(240, 240));

    let output_settings = OutputSettingsBuilder::new().scale(2).build();
    let mut window = Window::new("Clock", &output_settings);
    let client = reqwest::blocking::Client::new();
    let url = "http://127.0.0.1:3000/api/aircraft";

    // // mock planes
    // let mut planes = [
    //     SimCraft::new(),
    //     SimCraft::new(),
    //     SimCraft::new(),
    //     SimCraft::new(),
    //     SimCraft::new(),
    // ];
    //

    let mut scale = RadarScale::Km30;
    let mut raw_airport = None;
    let update_interval = Duration::from_secs(2);
    let mut next_update = Instant::now();

    let mut raw_aircraft: Vec<RawAPIArcraft> = Vec::new();

    window.update(&display);
    'running: loop {
        let mut redraw = false;
        for event in window.events() {
            match event {
                SimulatorEvent::Quit => break 'running Ok(()),
                SimulatorEvent::MouseButtonDown { .. } => {
                    scale = scale.next();
                    redraw = true;
                }
                _ => {}
            }
        }
        if Instant::now() >= next_update {
            if raw_airport.is_none() {
                match fetch_airport(&client) {
                    Ok(airport) => raw_airport = airport,
                    Err(error) => eprintln!("Airport fetch failed: {error}"),
                }
            }

            match fetch_aircraft(&client, url) {
                Ok(new_aircraft) => {
                    raw_aircraft = new_aircraft;
                }
                Err(error) => {
                    eprintln!("Aircraft fetch failed: {error}");
                }
            }

            next_update += update_interval;
            redraw = true;
        }
        if redraw {
            let aircraft = raw_aircraft
                .iter()
                .map(|aircraft| {
                    let track = aircraft.track.and_then(track_to_heading).unwrap_or(0.0);
                    rusty_radar_graphics::Aircraft::new(
                        aircraft.position_offset.x as f32,
                        aircraft.position_offset.y as f32,
                        track,
                        &aircraft.label,
                    )
                })
                .collect::<Vec<_>>();

            // for plane in &mut planes {
            //     if !plane.update() {
            //         *plane = SimCraft::new();
            //     }
            // }
            // let aircraft = planes.each_ref().map(SimCraft::to_aircraft);
            // display.clear(Rgb565::BLACK)?;
            // rusty_radar_graphics::draw_face(&mut display)?;
            // rusty_radar_graphics::draw_scale(&mut display, rusty_radar_graphics::RadarScale::Km5)?;
            // rusty_radar_graphics::draw_frame(&mut display, RadarScale::Km5)?;
            // rusty_radar_graphics::draw_planes(&mut display, &aircraft)?;
            let runways;
            let airport = if let Some(raw) = &raw_airport {
                runways = raw
                    .runways
                    .iter()
                    .map(ApiRunway::to_runway)
                    .collect::<Vec<_>>();
                Some(Airport::new(
                    &raw.icao,
                    raw.position_offset.x as f32,
                    raw.position_offset.y as f32,
                    &runways,
                ))
            } else {
                None
            };
            rusty_radar_graphics::draw(&mut display, scale, &aircraft, airport.as_ref(), 156.0)?;
            window.update(&display);
        }

        thread::sleep(Duration::from_millis(50));
    }
}
