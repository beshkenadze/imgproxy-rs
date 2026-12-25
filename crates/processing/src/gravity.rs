use std::mem::swap;

use imgproxy_options::{Options, keys};

use crate::GravityType;

fn rotate_type(t: GravityType, angle: i64) -> GravityType {
    use GravityType::*;

    match angle {
        90 => match t {
            North => West,
            East => North,
            South => East,
            West => South,
            NorthWest => SouthWest,
            NorthEast => NorthWest,
            SouthWest => SouthEast,
            SouthEast => NorthEast,
            t => t,
        },
        180 => match t {
            North => South,
            East => West,
            South => North,
            West => East,
            NorthWest => SouthEast,
            NorthEast => SouthWest,
            SouthWest => NorthEast,
            SouthEast => NorthWest,
            t => t,
        },
        270 => match t {
            North => East,
            East => South,
            South => West,
            West => North,
            NorthWest => NorthEast,
            NorthEast => SouthEast,
            SouthWest => NorthWest,
            SouthEast => SouthWest,
            t => t,
        },
        _ => t,
    }
}

fn flip_x_type(t: GravityType) -> GravityType {
    use GravityType::*;

    match t {
        East => West,
        West => East,
        NorthWest => NorthEast,
        NorthEast => NorthWest,
        SouthWest => SouthEast,
        SouthEast => SouthWest,
        t => t,
    }
}

fn flip_y_type(t: GravityType) -> GravityType {
    use GravityType::*;

    match t {
        North => South,
        South => North,
        NorthWest => SouthWest,
        NorthEast => SouthEast,
        SouthWest => NorthWest,
        SouthEast => NorthEast,
        t => t,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GravityOptions {
    pub(crate) gravity_type: GravityType,
    pub(crate) x: f64,
    pub(crate) y: f64,
}

impl GravityOptions {
    /// Reads the options under `prefix`; `def_type` is used if the type is not
    /// set.
    pub(crate) fn new(o: &Options, prefix: &str, def_type: GravityType) -> Self {
        let key = |suffix| format!("{prefix}{suffix}");

        Self {
            gravity_type: o.get(&key(keys::SUFFIX_TYPE), def_type),
            x: o.get_float(&key(keys::SUFFIX_X_OFFSET), 0.0),
            y: o.get_float(&key(keys::SUFFIX_Y_OFFSET), 0.0),
        }
    }

    /// Rotates and flips the gravity options so that they correspond to the
    /// image before rotation and flipping.
    ///
    /// By design, rotation and flipping are applied before cropping. But for
    /// performance reasons, we do cropping before rotation and flipping, so we
    /// need to adjust the gravity options. Cropping with the adjusted options
    /// and then rotating and flipping gives the same result as rotating and
    /// flipping first and then cropping with the original options.
    pub(crate) fn rotate_and_flip(&mut self, angle: i64, flip_x: bool, flip_y: bool) {
        use GravityType::*;

        let angle = angle % 360;

        if flip_x {
            self.gravity_type = flip_x_type(self.gravity_type);

            match self.gravity_type {
                Center | North | South => self.x = -self.x,
                FocusPoint => self.x = 1.0 - self.x,
                _ => {}
            }
        }

        if flip_y {
            self.gravity_type = flip_y_type(self.gravity_type);

            match self.gravity_type {
                Center | East | West => self.y = -self.y,
                FocusPoint => self.y = 1.0 - self.y,
                _ => {}
            }
        }

        self.gravity_type = rotate_type(self.gravity_type, angle);

        match angle {
            90 => {
                swap(&mut self.x, &mut self.y);
                match self.gravity_type {
                    Center | East | West => self.y = -self.y,
                    FocusPoint => self.y = 1.0 - self.y,
                    _ => {}
                }
            }
            180 => match self.gravity_type {
                Center => (self.x, self.y) = (-self.x, -self.y),
                North | South => self.x = -self.x,
                East | West => self.y = -self.y,
                FocusPoint => (self.x, self.y) = (1.0 - self.x, 1.0 - self.y),
                _ => {}
            },
            270 => {
                swap(&mut self.x, &mut self.y);
                match self.gravity_type {
                    Center | North | South => self.x = -self.x,
                    FocusPoint => self.x = 1.0 - self.x,
                    _ => {}
                }
            }
            _ => {}
        }
    }
}
