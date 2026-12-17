//! Research an institution makes from hired time.
//!
//! A simple module. The amount is unfocused experience on the market's
//! tech, see [`crate::playstate::PlayState::institutions_day`].

/// Experience one unit of hired time makes, times the time hired.
///
/// `per_time` is finite and `>= 0`. A non-positive rate makes none.
/// Returns the experience.
pub fn from_time(hired: f64, per_time: f64) -> f64 {
    if hired <= 0.0 || per_time <= 0.0 {
        return 0.0;
    }
    hired * per_time
}
