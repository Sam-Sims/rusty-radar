use embedded_graphics::geometry::Point;
use micromath::F32Ext;

use crate::RadarScale;

pub(crate) struct Projection {
    center: Point,
    radar_radius: i32,
    pub(crate) scale: RadarScale,
    pixels_per_meter: f32,
    sin: f32,
    cos: f32,
}

impl Projection {
    pub fn new(center: Point, radar_radius: i32, scale: RadarScale, top_heading: f32) -> Self {
        let pixels_per_meter = radar_radius as f32 / scale.to_meters() as f32;

        let (sin, cos) = top_heading.to_radians().sin_cos();

        Self {
            center,
            radar_radius,
            scale,
            pixels_per_meter,
            sin,
            cos,
        }
    }

    pub fn project(&self, x: f32, y: f32) -> Point {
        let rotated_x = x * self.cos - y * self.sin;
        let rotated_y = -(x * self.sin + y * self.cos);

        self.center
            + Point::new(
                (rotated_x * self.pixels_per_meter).round() as i32,
                (rotated_y * self.pixels_per_meter).round() as i32,
            )
    }

    pub fn contains_pixel(&self, point: Point) -> bool {
        let offset = point - self.center;
        offset.x * offset.x + offset.y * offset.y < self.radar_radius * self.radar_radius
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        let radius_meters = self.scale.to_meters() as f32;

        x * x + y * y <= radius_meters * radius_meters
    }
}
