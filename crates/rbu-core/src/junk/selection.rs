use crate::safety::FolderPreview;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    None,
    Mixed,
    All,
}

#[derive(Clone, Debug)]
pub enum CleanupChoice {
    Whole,
    Only(FolderSelection),
}

/// Indices refer only to this scan. No paths are supplied by the UI.
#[derive(Clone, Debug)]
pub struct FolderSelection {
    pub(super) tree: Arc<FolderPreview>,
    marks: Vec<Mark>,
}

impl FolderSelection {
    pub fn new(tree: Arc<FolderPreview>, checked: bool) -> Self {
        let marks = vec![if checked { Mark::All } else { Mark::None }; tree.entries.len()];
        Self { tree, marks }
    }

    pub fn mark(&self, index: usize) -> Mark {
        self.marks[index]
    }

    pub fn summary(&self) -> Mark {
        summary(&self.marks)
    }

    pub fn count(&self) -> usize {
        self.marks.iter().filter(|&&m| m == Mark::All).count()
    }

    pub fn toggle(&mut self, index: usize) {
        let entries = &self.tree.entries;
        let Some(entry) = entries.get(index) else {
            return;
        };
        let mark = if self.marks[index] == Mark::All {
            Mark::None
        } else {
            Mark::All
        };
        let end = index
            + 1
            + entries[index + 1..]
                .iter()
                .take_while(|e| e.depth > entry.depth)
                .count();
        self.marks[index..end].fill(mark);
        // A nonempty folder follows its children. Empty folders have their own checkbox.
        let mut depth = entry.depth;
        for i in (0..index).rev() {
            if depth == 0 {
                break;
            }
            if entries[i].depth < depth {
                depth = entries[i].depth;
                let end = i
                    + 1
                    + entries[i + 1..]
                        .iter()
                        .take_while(|e| e.depth > depth)
                        .count();
                self.marks[i] = summary(&self.marks[i + 1..end]);
            }
        }
    }

    pub fn selected_bytes(&self) -> u64 {
        self.tree
            .entries
            .iter()
            .zip(&self.marks)
            .filter(|(_, m)| **m == Mark::All)
            .filter_map(|(e, _)| e.bytes)
            .fold(0, u64::saturating_add)
    }

    /// Match each successful result to its own branch when writing history.
    pub fn target_sizes(&self, root: &Path) -> std::collections::BTreeMap<String, u64> {
        self.targets(root)
            .unwrap_or_default()
            .into_iter()
            .map(|(path, i)| {
                let entry = &self.tree.entries[i];
                let bytes = entry.bytes.unwrap_or_else(|| {
                    self.tree.entries[i + 1..]
                        .iter()
                        .take_while(|e| e.depth > entry.depth)
                        .filter_map(|e| e.bytes)
                        .fold(0, u64::saturating_add)
                });
                (path.display().to_string(), bytes)
            })
            .collect()
    }

    pub(super) fn unchanged(
        &self,
        fs: &dyn crate::ports::FileSystem,
        path: &Path,
        index: usize,
    ) -> bool {
        let entry = &self.tree.entries[index];
        if !fs.exists(path)
            || fs.is_dir(path) != entry.bytes.is_none()
            || (entry.bytes.is_some() && fs.modified(path) != entry.modified)
        {
            return false;
        }
        if let Some(bytes) = entry.bytes {
            return fs.file_size(path) == Some(bytes);
        }
        let mut fresh = FolderPreview::default();
        let Ok(check) = crate::safety::inspect_directory_tree(
            fs,
            path,
            &crate::safety::PathRole::AppDataDirectory,
            Some(&mut fresh),
        ) else {
            return false;
        };
        if check.block_reason().is_some() {
            return false;
        }
        for child in &mut fresh.entries {
            child.depth += entry.depth + 1;
        }
        self.tree.entries[index + 1..]
            .iter()
            .take_while(|e| e.depth > entry.depth)
            .eq(&fresh.entries)
    }

    /// Emit only the outermost fully checked branches. A mixed ancestor
    /// must never be submitted to a recursive file remover.
    pub(super) fn targets(&self, root: &Path) -> Option<Vec<(PathBuf, usize)>> {
        let mut paths = Vec::new();
        let mut parent = root.to_owned();
        let mut depth = 0;
        let mut index = 0;
        let entries = &self.tree.entries;
        while let Some(entry) = entries.get(index) {
            while depth > entry.depth {
                parent.pop();
                depth -= 1;
            }
            let name = &entry.name;
            if depth != entry.depth
                || name.is_empty()
                || name == "."
                || name.ends_with(['.', ' '])
                || name.contains(['/', '\\', ':', '\0'])
            {
                return None;
            }
            let mark = self.marks[index];
            index += 1;
            if mark == Mark::Mixed {
                if entry.bytes.is_some() {
                    return None;
                }
                parent.push(name);
                depth += 1;
                continue;
            }
            if mark == Mark::All {
                paths.push((parent.join(name), index - 1));
            }
            while index < entries.len() && entries[index].depth > depth {
                if self.marks[index] != mark {
                    return None;
                }
                index += 1;
            }
        }
        (!paths.is_empty()).then_some(paths)
    }
}

fn summary(marks: &[Mark]) -> Mark {
    if marks.iter().all(|m| *m == Mark::None) {
        Mark::None
    } else if marks.iter().all(|m| *m == Mark::All) {
        Mark::All
    } else {
        Mark::Mixed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safety::PreviewEntry;

    #[test]
    fn only_checked_branches_are_covered_after_mixed_edits() {
        let mut seed = 917u32;
        let mut next = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as usize
        };
        for _ in 0..32 {
            let mut tree = FolderPreview::default();
            let mut paths = Vec::new();
            let root = Path::new("root");
            let mut parent = root.to_owned();
            let mut depth = 0;
            for n in 0..64 {
                while depth > 0 && next() % 3 == 0 {
                    parent.pop();
                    depth -= 1;
                }
                let folder = depth < 6 && next() % 3 == 0;
                let name = format!("node-{n}");
                paths.push(parent.join(&name));
                if folder {
                    parent.push(&name);
                    tree.subfolders += 1;
                }
                tree.entries.push(PreviewEntry {
                    depth,
                    name,
                    bytes: (!folder).then_some(1),
                    modified: None,
                });
                if folder {
                    depth += 1;
                }
            }
            let mut pick = FolderSelection::new(Arc::new(tree), false);
            let mut expected = vec![false; paths.len()];
            for _ in 0..40 {
                let i = next() % paths.len();
                let value = !expected[i];
                for (j, path) in paths.iter().enumerate() {
                    if path.starts_with(&paths[i]) {
                        expected[j] = value;
                    }
                }
                for j in (0..i).rev() {
                    if paths[i].starts_with(&paths[j]) {
                        expected[j] = (j + 1..paths.len())
                            .filter(|&k| paths[k].starts_with(&paths[j]))
                            .all(|k| expected[k]);
                    }
                }
                pick.toggle(i);
                let targets = pick.targets(root).unwrap_or_default();
                for (j, path) in paths.iter().enumerate() {
                    assert_eq!(
                        targets.iter().filter(|(p, _)| path.starts_with(p)).count(),
                        usize::from(expected[j])
                    );
                }
            }
        }
    }
}
