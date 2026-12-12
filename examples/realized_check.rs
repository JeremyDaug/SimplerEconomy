//! Show the realized formula with and without extras.
use simpler_economy::game::auction_note::{realized_profit, realized_safe_share};

fn main() {
    // No extras: actual == baseline. Safe share 1. Sold 1, decayed 1, price 2, held 1.
    let share = realized_safe_share(1.0, 1.0);
    let net = realized_profit(1.0, 1.0, 2.0, share, 0.0, 1.0);
    println!("no extras: share={share:.2} net={net:.2}");

    // Extras: made 2 from baseline 1. Decayed 1 of them.
    let share = realized_safe_share(1.0, 2.0);
    let net = realized_profit(1.0, 1.0, 2.0, share, 0.0, 1.0);
    println!("with extras: share={share:.2} net={net:.2}");

    // Same extras but optional cost of 0.5 per held.
    let net = realized_profit(1.0, 1.0, 2.0, share, 0.5, 1.0);
    println!("with extras + cost 0.5: net={net:.2}");
}
