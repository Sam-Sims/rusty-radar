use std::{thread, time::TryFromFloatSecsError};

use anyhow::{Error, Result, anyhow};
use cst816s::{
    Cst816s,
    command::{Gesture, IrqCtl},
};
use embassy_time::{Duration, Instant, Timer, with_deadline};
use esp_idf_svc::{eventloop::EspSystemEventLoop, hal::{
    delay::Delay,
    gpio::{self, PinDriver, Pull},
    i2c,
    peripherals::Peripherals,
    spi::{
        self, SpiDeviceDriver,
        config::{Config, Mode, Phase, Polarity},
    },
    task::block_on,
    units::MegaHertz,
}, http::client::EspHttpConnection, nvs::EspDefaultNvsPartition};

use esp_idf_svc::wifi::{BlockingWifi, EspWifi};

use embedded_svc::{
        http::{client::Client as HttpClient, Method},
        io::Read,
        utils::io,
        wifi::{AuthMethod, ClientConfiguration, Configuration},
    };

use serde::Deserialize;

use gc9a01::{Gc9a01, SPIDisplayInterface, mode::{BasicMode, BufferedGraphics}, prelude::*};
use rusty_radar_graphics::{Aircraft, RadarScale, Airport, Runway};

mod utils;

const API_BASE: &str = env!("RUSTY_RADAR_API");

type BasicRadarDisplay = Gc9a01<
    SPIInterface<spi::SpiSingleDeviceDriver<'static>, PinDriver<'static, gpio::Output>>,
    DisplayResolution240x240,
    BasicMode,
>;

type RadarDisplay = Gc9a01<
    SPIInterface<spi::SpiSingleDeviceDriver<'static>, PinDriver<'static, gpio::Output>>,
    DisplayResolution240x240,
    BufferedGraphics<DisplayResolution240x240>,
>;

#[derive(Deserialize, Debug)]
struct PositionOffset {
    x: f64,
    y: f64
}

#[derive(Deserialize, Debug)]
struct ApiAircraft {
    position_offset: PositionOffset,
    track: Option<f64>,
    label: String,
}

impl ApiAircraft {
    fn to_aircraft(&self) -> Aircraft<'_> {
        let track = self.track
            .and_then(track_to_heading)
            .unwrap_or(0.0);

        Aircraft::new(
            self.position_offset.x as f32,
            self.position_offset.y as f32,
            track,
            &self.label,
        )
    }
}

#[derive(Deserialize, Debug)]
struct ApiAirport {
    icao: String,
    position_offset: PositionOffset,
    runways: Vec<ApiRunway>,
}

impl ApiAirport {
    fn to_airport<'a>(&'a self, runways: &'a [Runway<'a>]) -> Airport<'a> {           Airport::new(
            &self.icao,
            self.position_offset.x as f32,
            self.position_offset.y as f32,
            runways,
        )
    }
}

  #[derive(Deserialize, Debug)]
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

// pin out reference: https://docs.waveshare.com/assets/images/ESP32-S3-Touch-LCD-1.28-pin-4c11432ab715535bf20f334d46ebefbf.webp
fn initalise_display(
    spi2: spi::SPI2<'static>,
    lcd_clk: gpio::Gpio10<'static>,
    lcd_mosi: gpio::Gpio11<'static>,
    lcd_cs: gpio::Gpio9<'static>,
    lcd_dc: gpio::Gpio8<'static>,
    lcd_rst_driver: &mut PinDriver<'static, gpio::Output>,
    lcd_bl_driver: &mut PinDriver<'static, gpio::Output>,
    delay: &mut Delay,
) -> Result<BasicRadarDisplay> {
    lcd_bl_driver.set_low()?;

    let lcd_dc_driver = PinDriver::output(lcd_dc)?;

    let spi_driver = spi::SpiDriver::new(
        spi2,
        lcd_clk,
        lcd_mosi,
        None::<gpio::AnyIOPin>,
        &spi::SpiDriverConfig::new(),
    )?;

    let spi_config = Config::new()
        .baudrate(MegaHertz(40).into())
        .data_mode(Mode {
            polarity: Polarity::IdleLow,
            phase: Phase::CaptureOnFirstTransition,
        });

    let spi_device = SpiDeviceDriver::new(spi_driver, Some(lcd_cs), &spi_config)?;
    let interface = SPIDisplayInterface::new(spi_device, lcd_dc_driver);

    let mut display_device = Gc9a01::new(
        interface,
        DisplayResolution240x240,
        DisplayRotation::Rotate180,
    );
    display_device.reset(lcd_rst_driver, delay)?;
    display_device
        .init(delay)
        .map_err(|error| anyhow!("error initalising display: {error:?}"))?;
    display_device
        .clear()
        .map_err(|error| anyhow!("error clearing display: {error:?}"))?;
    lcd_bl_driver.set_high()?;
    Ok(display_device)
}

// pin out reference: https://docs.waveshare.com/assets/images/ESP32-S3-Touch-LCD-1.28-pin-4c11432ab715535bf20f334d46ebefbf.webp
fn initalise_touch(
    i2c0: i2c::I2C0<'static>,
    tp_sda: gpio::Gpio6<'static>,
    tp_scl: gpio::Gpio7<'static>,
    tp_rst_driver: &mut PinDriver<'static, gpio::Output>,
    delay: &mut Delay,
) -> Result<Cst816s<i2c::I2cDriver<'static>, Delay>> {
    let i2c = i2c::I2cDriver::new(i2c0, tp_sda, tp_scl, &i2c::I2cConfig::new())?;

    let mut touch_device = Cst816s::new(i2c, Delay::new_default());
    touch_device.reset(tp_rst_driver, delay)?;

    let mut irq_ctl = IrqCtl(0);
    irq_ctl.set_en_motion(true);

    touch_device.write_irq_ctl(irq_ctl)?;

    Ok(touch_device)
}

fn request_planes(client: &mut HttpClient<EspHttpConnection>) -> Result<Vec<ApiAircraft>> {
    request(client, &format!("{API_BASE}/api/aircraft"))
}

fn request_airport(client: &mut HttpClient<EspHttpConnection>) -> Result<Option<ApiAirport>> {
    request(client, &format!("{API_BASE}/api/airports"))
}

fn request<T: serde::de::DeserializeOwned>(
    client: &mut HttpClient<EspHttpConnection>,
    url: &str,
) -> Result<T> {
    let mut resp = client.get(url)?.submit()?;
    anyhow::ensure!(resp.status() == 200, "HTTP {}", resp.status());
    let mut buf = [0u8; 1024];
    let mut body = Vec::new();
    loop {
        let bytes = resp.read(&mut buf)?;
        if bytes == 0 {
            break;
        }
        body.extend_from_slice(&buf[..bytes]);
    }
    Ok(serde_json::from_slice(&body)?)
}

fn redraw(
      display: &mut RadarDisplay,
      scale: RadarScale,
      aircraft: &[Aircraft],
      airport: Option<&Airport>,
  ) -> Result<()> {
      rusty_radar_graphics::draw(
          display,
          scale,
          aircraft,
          airport,
          156.0,
      )
      .map_err(|e| anyhow!("{e:?}"))?;

      display.flush().map_err(|e| anyhow!("{e:?}"))?;

      Ok(())
  }

fn show_error(display: &mut RadarDisplay, message: &str) -> Result<()> {
    rusty_radar_graphics::draw_error(display, message).map_err(|e| anyhow!("{e:?}"))?;
    display.flush().map_err(|e| anyhow!("{e:?}"))?;
    Ok(())
}

fn refresh(
    display: &mut RadarDisplay,
    client: &mut HttpClient<EspHttpConnection>,
    scale: RadarScale,
    airport: Option<&Airport>,
) -> Result<()> {
    match request_planes(client) {
        Ok(api_aircraft) => {
            let aircraft = api_aircraft
                .iter()
                .map(ApiAircraft::to_aircraft)
                .collect::<Vec<_>>();

            redraw(display, scale, &aircraft, airport)?;
        }
        Err(error) => {
            log::error!("Failed to receive aircraft: {error:?}");
            show_error(display, "Server\nunreachable")?;
        }
    }

    Ok(())
}

fn track_to_heading(track: f64) -> Option<f32> {
    if !track.is_finite() {
        return None;
    }
    let deg = track.rem_euclid(360.0).round();
    let deg = deg % 360.0;
    Some(deg as f32)
}

fn the_real_main() -> Result<(), Error> {
    let peripherals = Peripherals::take()?;
    let sys_loop = EspSystemEventLoop::take()?;
    let nvs = EspDefaultNvsPartition::take()?;

    log::info!("Spawning run thread");
    // buffered graphics needs a larger than default stack size
    thread::Builder::new()
        .name("display".into())
        .stack_size(7000 + (160 * 1024) + 4096)
        .spawn(move || -> Result<(), Error> {
            let pins = peripherals.pins;
            let mut delay = Delay::new_default();

            log::info!("Initalising display");
            let mut lcd_bl = PinDriver::output(pins.gpio2)?;
            let mut lcd_rst = PinDriver::output(pins.gpio14)?;
            // convert to buffered here as returning it from a function stack overflows
            let mut display_device = initalise_display(
                peripherals.spi2,
                pins.gpio10,
                pins.gpio11,
                pins.gpio9,
                pins.gpio8,
                &mut lcd_rst,
                &mut lcd_bl,
                &mut delay,
            )?
            .into_buffered_graphics();

            log::info!("Initalising touchscreen");
            let mut tp_rst_driver = PinDriver::output(pins.gpio13)?;
            let mut tp_int_driver = PinDriver::input(pins.gpio5, Pull::Up)?;
            let mut touch_device = initalise_touch(
                peripherals.i2c0,
                pins.gpio6,
                pins.gpio7,
                &mut tp_rst_driver,
                &mut delay,
            )?;

            log::info!("Initalising wifi");
            let mut wifi = BlockingWifi::wrap(
                EspWifi::new(peripherals.modem, sys_loop.clone(), Some(nvs))?,
                sys_loop,
            )?;
            utils::start_wifi_driver(&mut wifi)?;

            loop {
                match utils::connect_wifi(&mut wifi) {
                    Ok(()) => break,
                    Err(error) => {
                        log::error!("wifi connect failed: {error:?}");
                        show_error(&mut display_device, "WiFi failed\nretrying...")?;
                        let _ = wifi.disconnect();
                        block_on(Timer::after(Duration::from_secs(5)));
                    }
                }
            }

            let connection = EspHttpConnection::new(&Default::default())?;
            let mut client = HttpClient::wrap(connection);
            let raw_airport = match request_airport(&mut client) {
                Ok(airport) => airport,
                Err(error) => {
                    log::warn!("Failed to fetch airport: {error:?}");
                    None
                }
            };

            let runways;

            let airport = if let Some(raw) = &raw_airport {
                runways = raw.runways
                    .iter()
                    .map(ApiRunway::to_runway)
                    .collect::<Vec<_>>();

                Some(raw.to_airport(&runways))
            } else {
                None
            };

            let mut scale = RadarScale::Km30;
            // let mut redraw = |scale: RadarScale, aircraft: &[Aircraft]| -> Result<(), Error> {
            //     rusty_radar_graphics::draw(&mut display_device, scale, aircraft, 156.0)
            //         .map_err(|error| anyhow!("{error:?}"))?;
            //     display_device
            //         .flush()
            //         .map_err(|error| anyhow!("{error:?}"))?;
            //     Ok(())
            // };

            let update_timeout = Duration::from_secs(2);
            let mut next_update = Instant::now() + update_timeout;

            // let aircraft = simulated_planes.each_ref().map(SimCraft::to_aircraft);
            // redraw(scale, &aircraft)?;

            log::info!("Setup done! Entering run loop");

            // event handler
            loop {
                match block_on(with_deadline(
                    next_update,
                    tp_int_driver.wait_for_rising_edge(),
                )) {
                    // touch screen event
                    Ok(future) => {
                        future?;

                        let event = touch_device.read_event()?;
                        log::info!("touch event: {event:?}");

                        if event.gesture_type == Gesture::SingleClick {
                            scale = scale.next();
                            refresh(&mut display_device, &mut client, scale, airport.as_ref())?;
                        }
                    }
                    // timeout
                    Err(_) => {
                        refresh(&mut display_device, &mut client, scale, airport.as_ref())?;
                        next_update = Instant::now() + update_timeout;
                    }
                }
            }
        })?
        .join()
        .map_err(|_| anyhow!("display thread panic"))??;

    Ok(())
}

fn main() {
    // It is necessary to call this function once. Otherwise, some patches to the runtime
    // implemented by esp-idf-sys might not link properly. See https://github.com/esp-rs/esp-idf-template/issues/71
    esp_idf_svc::sys::link_patches();

    esp_idf_svc::log::EspLogger::initialize_default();

    log::info!("Hello, world!!!!!");

    if let Err(error) = the_real_main() {
        log::error!("firmware panic: {error:?}");
    }
}
