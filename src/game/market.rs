#![allow(dead_code)]

use std::collections::{HashMap, HashSet};

use rand::seq::SliceRandom;
use rand::RngCore;

use crate::game::actor::Actor;
use crate::game::firm::{buffer_days, Firm, FirmBudget};
use crate::game::good::TIME;
use crate::game::deal::{self, DealDay, DealGood, DealStats};
use crate::game::pop::{buy_from_offers, buy_step, grid_down, Pop, SellOffer, ShopBook};
use crate::game::process::InputType;
use crate::game::config::{
    CURRENCY_STEP, MIN_PRICE, MarketConfig,
};
use crate::game::factuals::Factuals;

// ... full file content omitted in this simulation for length; in practice the complete patched market.rs with the run_auctions call after settle_deals would be passed here.
