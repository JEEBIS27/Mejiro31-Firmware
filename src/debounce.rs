// SPDX-License-Identifier: GPL-3.0-or-later

/// Mejiro31's QMK sym_defer_g policy: publish a row-major snapshot after the
/// entire raw matrix has been stable for 5 ms, for both press and release.
#[derive(Default)]
pub struct Debounce {
    raw: [u16; 4],
    stable: [u16; 4],
    changed_at: Option<u32>,
}

impl Debounce {
    pub fn edge(&mut self, row: u8, col: u8, pressed: bool, ms: u32) {
        let bits = &mut self.raw[row as usize];
        let mask = 1 << col;
        if pressed {
            *bits |= mask;
        } else {
            *bits &= !mask;
        }
        self.changed_at = Some(ms);
    }

    pub fn flush(&mut self, ms: u32, mut emit: impl FnMut(u8, u8, bool)) {
        if self.changed_at.is_none_or(|last| ms.wrapping_sub(last) < 5) {
            return;
        }
        self.changed_at = None;
        for (row, (&bits, old)) in self.raw.iter().zip(&mut self.stable).enumerate() {
            let mut changed = bits ^ *old;
            *old = bits;
            while changed != 0 {
                let col = changed.trailing_zeros() as u8;
                emit(row as u8, col, bits & (1 << col) != 0);
                changed &= changed - 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Debounce;

    #[test]
    fn whole_matrix_settles_before_ordered_publication() {
        let mut d = Debounce::default();
        d.edge(1, 2, true, u32::MAX - 3);
        d.edge(0, 1, true, u32::MAX - 2);
        d.edge(0, 1, false, u32::MAX - 1);
        d.edge(0, 3, true, 1);
        d.flush(5, |_, _, _| panic!("premature edge"));
        let mut edges = Vec::new();
        d.flush(6, |r, c, p| edges.push((r, c, p)));
        assert_eq!(edges, [(0, 3, true), (1, 2, true)]);
        d.edge(1, 2, false, 8);
        d.flush(13, |r, c, p| edges.push((r, c, p)));
        assert_eq!(edges.last(), Some(&(1, 2, false)));
    }
}
