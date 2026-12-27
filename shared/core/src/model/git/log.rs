//! Commits, and the lane layout of the commit graph.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub oid: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    /// Author time, seconds since the epoch.
    pub time: i64,
    /// Decorations: `HEAD -> main`, `origin/main`, `tag: v1`.
    pub refs: Vec<String>,
    pub summary: String,
}

/// Assigns commits to lanes row by row and draws each row, like `git log --graph`.
/// Feed commits in log order; it keeps state across pages.
#[derive(Debug, Clone, Default)]
pub struct GraphBuilder {
    /// The commit each lane is waiting for.
    lanes: Vec<Option<String>>,
}

impl GraphBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// The graph cells for `commit` (two columns per lane), e.g. `● │`, `├─╮`.
    pub fn row(&mut self, commit: &Commit) -> String {
        let oid = Some(commit.oid.clone());
        let col = match self.lanes.iter().position(|l| *l == oid) {
            Some(c) => c,
            None => self.free_lane(),
        };
        // Other lanes that were waiting for this commit join it here.
        let joining: Vec<usize> = (0..self.lanes.len())
            .filter(|&i| i != col && self.lanes[i] == oid)
            .collect();
        let before: Vec<bool> = self.lanes.iter().map(Option::is_some).collect();
        for &i in &joining {
            self.lanes[i] = None;
        }
        self.lanes[col] = commit.parents.first().cloned();
        // Further parents (merge commits) continue in existing or new lanes.
        let mut forks = Vec::new();
        for p in commit.parents.iter().skip(1) {
            if self.lanes.iter().any(|l| l.as_deref() == Some(p.as_str())) {
                continue;
            }
            let i = self.free_lane();
            self.lanes[i] = Some(p.clone());
            forks.push(i);
        }

        let width = self.lanes.len().max(before.len());
        let mut cells: Vec<char> = (0..width)
            .map(|i| {
                if before.get(i).copied().unwrap_or(false) && !joining.contains(&i) {
                    '│'
                } else {
                    ' '
                }
            })
            .collect();
        let mut spacers = vec![' '; width];
        cells[col] = '●';
        let connect = |cells: &mut Vec<char>, spacers: &mut Vec<char>, to: usize, up: bool| {
            let (lo, hi) = (col.min(to), col.max(to));
            cells[to] = match (to > col, up) {
                (true, true) => '╯',
                (true, false) => '╮',
                (false, true) => '╰',
                (false, false) => '╭',
            };
            for s in spacers.iter_mut().take(hi).skip(lo) {
                *s = '─';
            }
            for c in cells.iter_mut().take(hi).skip(lo + 1) {
                *c = if *c == '│' { '┼' } else { '─' };
            }
        };
        for &j in &joining {
            connect(&mut cells, &mut spacers, j, true);
        }
        for &f in &forks {
            connect(&mut cells, &mut spacers, f, false);
        }
        // Drop lanes that ended at the right edge.
        while self.lanes.last().is_some_and(Option::is_none) {
            self.lanes.pop();
        }
        let mut out = String::with_capacity(width * 2);
        for i in 0..width {
            out.push(cells[i]);
            out.push(spacers[i]);
        }
        out.trim_end().to_string()
    }

    fn free_lane(&mut self) -> usize {
        match self.lanes.iter().position(Option::is_none) {
            Some(i) => i,
            None => {
                self.lanes.push(None);
                self.lanes.len() - 1
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(oid: &str, parents: &[&str]) -> Commit {
        Commit {
            oid: oid.into(),
            parents: parents.iter().map(|p| p.to_string()).collect(),
            author: String::new(),
            email: String::new(),
            time: 0,
            refs: Vec::new(),
            summary: String::new(),
        }
    }

    #[test]
    fn linear_history_is_one_lane() {
        let mut g = GraphBuilder::new();
        assert_eq!(g.row(&c("c", &["b"])), "●");
        assert_eq!(g.row(&c("b", &["a"])), "●");
        assert_eq!(g.row(&c("a", &[])), "●");
    }

    #[test]
    fn merge_forks_then_joins() {
        // m merges f into main; f and b both come from a.
        let mut g = GraphBuilder::new();
        let rows: Vec<String> = [
            c("m", &["b", "f"]),
            c("f", &["a"]),
            c("b", &["a"]),
            c("a", &[]),
        ]
        .iter()
        .map(|x| g.row(x))
        .collect();
        assert_eq!(rows, vec!["●─╮", "│ ●", "● │", "●─╯"]);
    }
}
