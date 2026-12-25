use imgproxy_base::imath;

use crate::GravityType;
use crate::gravity::GravityOptions;

/// Returns the left and top offsets of the inner rectangle.
pub(crate) fn calc_position(
    width: i64,
    height: i64,
    inner_width: i64,
    inner_height: i64,
    gravity: &GravityOptions,
    dpr: f64,
    allow_overflow: bool,
) -> (i64, i64) {
    use GravityType::*;

    let (mut left, mut top);

    if gravity.gravity_type == FocusPoint {
        let point_x = imath::scale_to_even(width, gravity.x);
        let point_y = imath::scale_to_even(height, gravity.y);

        left = point_x - inner_width / 2;
        top = point_y - inner_height / 2;
    } else {
        let offset = |size, value: f64| {
            if value.abs() >= 1.0 {
                imath::round_to_even(value * dpr)
            } else {
                imath::scale_to_even(size, value)
            }
        };
        let off_x = offset(width, gravity.x);
        let off_y = offset(height, gravity.y);

        left = imath::shrink_to_even(width - inner_width + 1, 2.0) + off_x;
        top = imath::shrink_to_even(height - inner_height + 1, 2.0) + off_y;

        if matches!(gravity.gravity_type, North | NorthEast | NorthWest) {
            top = off_y;
        }

        if matches!(gravity.gravity_type, East | NorthEast | SouthEast) {
            left = width - inner_width - off_x;
        }

        if matches!(gravity.gravity_type, South | SouthEast | SouthWest) {
            top = height - inner_height - off_y;
        }

        if matches!(gravity.gravity_type, West | NorthWest | SouthWest) {
            left = off_x;
        }
    }

    let (min_x, max_x, min_y, max_y) = if allow_overflow {
        (-inner_width + 1, width - 1, -inner_height + 1, height - 1)
    } else {
        (0, width - inner_width, 0, height - inner_height)
    };

    // Not `clamp`: it panics if the minimum is above the maximum.
    left = left.min(max_x).max(min_x);
    top = top.min(max_y).max(min_y);

    (left, top)
}
