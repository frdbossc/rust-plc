//! How many errors in a row are too many. The engine and the drivers count the same way.

#[derive(Copy, Clone, Debug)]
pub struct ErrorLimit {
    limit: u32,
    in_a_row: u32,
}

impl ErrorLimit {
    /// The `limit`th error in a row is one too many. 0 counts as 1.
    pub fn new(limit: u32) -> Self {
        Self {
            limit: limit.max(1),
            in_a_row: 0,
        }
    }

    /// Counts an error. True when it is one too many.
    pub fn add(&mut self) -> bool {
        self.in_a_row = self.in_a_row.saturating_add(1);
        self.in_a_row >= self.limit
    }

    pub fn clear(&mut self) {
        self.in_a_row = 0;
    }

    pub fn in_a_row(&self) -> u32 {
        self.in_a_row
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nth_error_in_a_row_is_too_many() {
        for (limit, allowed) in [(0, 0), (1, 0), (3, 2)] {
            let mut errors = ErrorLimit::new(limit);
            for _ in 0..2 {
                for _ in 0..allowed {
                    assert!(!errors.add(), "limit {limit}");
                }
                errors.clear();
            }
            for _ in 0..allowed {
                assert!(!errors.add(), "limit {limit}");
            }
            assert!(errors.add(), "limit {limit}");
        }
    }
}
