//! `config check`'s view of the layers: which findings are errors, where each
//! one is printed, and which are notes that never fail the check.

use std::path::PathBuf;

use super::{LayerReport, LayerState};

/// One layer's lines in `config check`.
#[derive(Debug)]
pub(crate) struct LayerCheck {
    pub(crate) name: &'static str,
    pub(crate) path: PathBuf,
    pub(crate) state: LayerState,
    /// Problems of the merged config that this layer's own keys cause.
    pub(crate) errors: Vec<String>,
    /// Problems of this layer alone that the merged config does not have.
    pub(crate) notes: Vec<String>,
    /// This layer's problems alone, used only while sorting.
    alone: Vec<String>,
}

#[derive(Debug)]
pub(crate) struct ConfigCheck {
    pub(crate) layers: Vec<LayerCheck>,
    /// Problems of the merged config that no single layer causes.
    pub(crate) merged: Vec<String>,
    /// Layer read, parse and deserialize failures and unknown keys.
    pub(crate) other: Vec<String>,
}

impl ConfigCheck {
    /// Whether the check fails. Notes never fail it.
    pub(crate) fn failed(&self) -> bool {
        !self.other.is_empty()
            || !self.merged.is_empty()
            || self.layers.iter().any(|layer| !layer.errors.is_empty())
    }
}

/// Sorts every finding of the layered config for `config check`:
/// - a semantic problem of the merged config is an error, printed once:
///   under the layer whose own keys cause it (the winning one when several
///   do), else under "merged";
/// - a problem of one layer alone that the merged config does not have is a
///   note under that layer, and never fails the check;
/// - read, parse and deserialize failures and unknown keys stay as they are.
pub(crate) fn check_layers() -> ConfigCheck {
    let (loaded, reports) = super::load_with_layers();
    let merged_semantic = unique(loaded.config.collect_diagnostics());
    let mut layers: Vec<LayerCheck> = reports
        .into_iter()
        .map(|report: LayerReport| LayerCheck {
            notes: unique(
                report
                    .diagnostics
                    .iter()
                    .filter(|diagnostic| !merged_semantic.contains(diagnostic))
                    .cloned()
                    .collect(),
            ),
            name: report.name,
            path: report.path,
            state: report.state,
            errors: Vec::new(),
            alone: report.diagnostics,
        })
        .collect();
    let mut merged = Vec::new();
    for diagnostic in &merged_semantic {
        // Layers are in merge order, so the last match is the one in effect.
        let owner = layers
            .iter_mut()
            .rev()
            .find(|layer| layer.alone.contains(diagnostic));
        match owner {
            Some(layer) => layer.errors.push(diagnostic.clone()),
            None => merged.push(diagnostic.clone()),
        }
    }
    let other = unique(
        loaded
            .diagnostics
            .into_iter()
            .filter(|diagnostic| !merged_semantic.contains(diagnostic))
            .collect(),
    );
    for layer in &mut layers {
        layer.alone.clear();
    }
    ConfigCheck {
        layers,
        merged,
        other,
    }
}

/// `lines` with repeats removed, first occurrence kept.
fn unique(mut lines: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    lines.retain(|line| seen.insert(line.clone()));
    lines
}
