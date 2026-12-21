use embedded_graphics::{
    mono_font::{MonoTextStyle, ascii::FONT_4X6},
    pixelcolor::Rgb565,
    prelude::*,
    primitives::{Line, PrimitiveStyle},
    text::{Alignment, Text},
};
use micromath::F32Ext;

use crate::{RadarScale, geometry::Projection};

const RUNWAY_COLOUR: Rgb565 = Rgb565::new(9, 38, 20);
const CENTRELINE_COLOUR: Rgb565 = Rgb565::new(3, 20, 11);

pub struct Airport<'a> {
    icao: &'a str,
    x: f32,
    y: f32,
    runways: &'a [Runway<'a>],
}

pub struct Runway<'a> {
    start: (f32, f32),
    end: (f32, f32),
    start_ident: &'a str,
    end_ident: &'a str,
}

impl<'a> Runway<'a> {
    pub fn new(
        start: (f32, f32),
        end: (f32, f32),
        start_ident: &'a str,
        end_ident: &'a str,
    ) -> Self {
        Self {
            start,
            end,
            start_ident,
            end_ident,
        }
    }

    fn draw<D>(&self, target: &mut D, projection: &Projection) -> Result<(), D::Error>
    where
        D: DrawTarget<Color = Rgb565>,
    {
        let start = projection.project(self.start.0, self.start.1);
        let end = projection.project(self.end.0, self.end.1);

        let width = match projection.scale {
            RadarScale::Km30 => 1,
            RadarScale::Km10 => 2,
            RadarScale::Km5 => 3,
        };
        let delta = end - start;
        let length = ((delta.x as f32).powi(2) + (delta.y as f32).powi(2)).sqrt();
        if length > 0.0 {
            let extension = Point::new(
                (delta.x as f32 * 36.0 / length).round() as i32,
                (delta.y as f32 * 36.0 / length).round() as i32,
            );
            for (threshold, tip, ident) in [
                (start, start - extension, self.start_ident),
                (end, end + extension, self.end_ident),
            ] {
                let dashes = Line::new(threshold, tip)
                    .points()
                    .enumerate()
                    .filter(|(index, point)| index % 8 >= 4 && projection.contains_pixel(*point))
                    .map(|(_, point)| Pixel(point, CENTRELINE_COLOUR));
                target.draw_iter(dashes)?;
                if matches!(projection.scale, RadarScale::Km5)
                    && projection.contains_pixel(threshold)
                {
                    let offset = if delta.x.abs() >= delta.y.abs() {
                        Point::new(0, -5)
                    } else {
                        Point::new(10, 2)
                    };
                    draw_label(target, ident, threshold + offset)?;
                }
            }
        }
        let runway =
            Line::new(start, end).into_styled(PrimitiveStyle::with_stroke(RUNWAY_COLOUR, width));
        target.draw_iter(
            runway
                .pixels()
                .filter(|Pixel(point, _)| projection.contains_pixel(*point)),
        )
    }
}

fn draw_label<D: DrawTarget<Color = Rgb565>>(
    target: &mut D,
    label: &str,
    position: Point,
) -> Result<(), D::Error> {
    Text::with_alignment(
        label,
        position,
        MonoTextStyle::new(&FONT_4X6, RUNWAY_COLOUR),
        Alignment::Center,
    )
    .draw(target)?;
    Ok(())
}

impl<'a> Airport<'a> {
    pub fn new(icao: &'a str, x: f32, y: f32, runways: &'a [Runway<'a>]) -> Self {
        Self {
            icao,
            x,
            y,
            runways,
        }
    }

    pub(crate) fn draw<D>(&self, target: &mut D, projection: &Projection) -> Result<(), D::Error>
    where
        D: DrawTarget<Color = Rgb565>,
    {
        for runway in self.runways {
            runway.draw(target, projection)?;
        }

        if projection.contains(self.x, self.y) {
            let position = projection.project(self.x, self.y);
            let vertical = self.runways.first().is_some_and(|runway| {
                let delta = projection.project(runway.end.0, runway.end.1)
                    - projection.project(runway.start.0, runway.start.1);
                delta.y.abs() > delta.x.abs()
            });
            let offset = if vertical {
                Point::new(-13, 2)
            } else {
                Point::new(0, 10)
            };
            draw_label(target, self.icao, position + offset)?;
        }
        Ok(())
    }
}
