use rand::RngCore;

/// Index into a non-empty list. `len` of 0 returns 0.
pub fn random_index(rng: &mut dyn RngCore, len: usize) -> usize {
    if len == 0 {
        0
    } else {
        (rng.next_u64() as usize) % len
    }
}

/// Linearly interpolate between `a` and `b` by `t`.
/// `a` is the value at `t=0`, and `b` is the value at `t=1`.
pub fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// Rounds away from zero to the next whole unit (`2.1` -> `3`, `-2.1` -> `-3`).
/// Whole values are unchanged.
pub fn whole_units_up(qty: f64) -> f64 {
    if qty > 0.0 {
        qty.ceil()
    } else if qty < 0.0 {
        qty.floor()
    } else {
        0.0
    }
}

/// # Fixed Hash Map
///
/// A [`std::collections::HashMap`] with a fixed hasher, for a lookup table
/// that is only read by key and never walked.
///
/// Building one draws no random hash keys, so adding such a table leaves the
/// keys, and so the walk order, of every other map as they were. That keeps
/// a run that seeds its randomness the same from build to build.
pub type FixedHashMap<K, V> =
    std::collections::HashMap<K, V, std::hash::BuildHasherDefault<std::collections::hash_map::DefaultHasher>>;

/// # Fixed Hasher
///
/// The hasher behind [`FixedHashMap`], [`HashMap`] and [`HashSet`]. Its keys
/// are fixed, unlike the random keys of the standard hasher, so a map or set
/// walks its entries in the same order in every process.
pub type FixedHasher = std::hash::BuildHasherDefault<std::collections::hash_map::DefaultHasher>;

/// # Hash Map
///
/// A [`std::collections::HashMap`] with [`FixedHasher`], so its walk order is
/// the same from process to process. Simulation code uses this in place of
/// the standard map, whose random hash keys made runs differ across processes.
pub type HashMap<K, V> = std::collections::HashMap<K, V, FixedHasher>;

/// # Hash Set
///
/// A [`std::collections::HashSet`] with [`FixedHasher`], so its walk order is
/// the same from process to process. See [`HashMap`].
pub type HashSet<T> = std::collections::HashSet<T, FixedHasher>;
