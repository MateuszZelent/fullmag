use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const TEXTURE_MONITOR_SCHEMA_VERSION: &str = "texture_monitor.v1";

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TextureMonitorPlaneIR {
    #[default]
    Auto,
    Xy,
    Xz,
    Yz,
}

impl TextureMonitorPlaneIR {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Xy => "xy",
            Self::Xz => "xz",
            Self::Yz => "yz",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TextureSliceModeIR {
    Auto,
    #[default]
    Midplane,
    #[serde(alias = "position", alias = "z_coordinate", alias = "plane_sample")]
    Coordinate,
    #[serde(alias = "layer")]
    LayerIndex,
    SlabAverage,
    #[serde(alias = "profile", alias = "layer_profile")]
    DepthProfile,
}

impl TextureSliceModeIR {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Midplane => "midplane",
            Self::Coordinate => "coordinate",
            Self::LayerIndex => "layer_index",
            Self::SlabAverage => "slab_average",
            Self::DepthProfile => "depth_profile",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TextureStoragePolicyIR {
    Preview,
    Tracks,
    #[default]
    Replayable,
}

impl TextureStoragePolicyIR {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Preview => "preview",
            Self::Tracks => "tracks",
            Self::Replayable => "replayable",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TextureFamilyIR {
    #[default]
    Auto,
    Vortex,
    Skyrmion,
    Lattice,
}

impl TextureFamilyIR {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Vortex => "vortex",
            Self::Skyrmion => "skyrmion",
            Self::Lattice => "lattice",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TextureAnalysisDeviceIR {
    #[default]
    Cpu,
    Gpu,
    Auto,
}

impl TextureAnalysisDeviceIR {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Gpu => "gpu",
            Self::Auto => "auto",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum TextureRoiBoundsIR {
    Flat([f64; 4]),
    Pairs([[f64; 2]; 2]),
    Named {
        u_min_m: f64,
        u_max_m: f64,
        v_min_m: f64,
        v_max_m: f64,
    },
}

impl TextureRoiBoundsIR {
    pub const fn normalized_bounds(&self) -> (f64, f64, f64, f64) {
        match self {
            Self::Flat([u_min, u_max, v_min, v_max]) => (*u_min, *u_max, *v_min, *v_max),
            Self::Pairs([[u_min, u_max], [v_min, v_max]]) => (*u_min, *u_max, *v_min, *v_max),
            Self::Named {
                u_min_m,
                u_max_m,
                v_min_m,
                v_max_m,
            } => (*u_min_m, *u_max_m, *v_min_m, *v_max_m),
        }
    }

    pub fn validate(&self, label: &str, errors: &mut Vec<String>) {
        let (u_min, u_max, v_min, v_max) = self.normalized_bounds();
        if !u_min.is_finite() || !u_max.is_finite() || !v_min.is_finite() || !v_max.is_finite() {
            errors.push(format!("{label}.roi_bounds_m must contain finite coordinates"));
            return;
        }
        if u_min >= u_max {
            errors.push(format!(
                "{label}.roi_bounds_m requires u_min_m < u_max_m (got {u_min} >= {u_max})"
            ));
        }
        if v_min >= v_max {
            errors.push(format!(
                "{label}.roi_bounds_m requires v_min_m < v_max_m (got {v_min} >= {v_max})"
            ));
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TextureMonitorSupportIR {
    #[serde(default)]
    pub plane: TextureMonitorPlaneIR,
    #[serde(default)]
    pub slice_mode: TextureSliceModeIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slice_coordinate_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slab_thickness_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roi_bounds_m: Option<TextureRoiBoundsIR>,
}

impl TextureMonitorSupportIR {
    pub fn validate(&self, label: &str, errors: &mut Vec<String>) {
        if let Some(coord) = self.slice_coordinate_m {
            if !coord.is_finite() {
                errors.push(format!("{label}.slice_coordinate_m must be finite"));
            }
        } else if self.slice_mode == TextureSliceModeIR::Coordinate {
            errors.push(format!(
                "{label}.slice_coordinate_m is required when slice_mode='coordinate'"
            ));
        }

        if self.slice_mode == TextureSliceModeIR::LayerIndex && self.layer_index.is_none() {
            errors.push(format!(
                "{label}.layer_index is required when slice_mode='layer_index'"
            ));
        }

        if let Some(thickness) = self.slab_thickness_m {
            if !thickness.is_finite() || thickness <= 0.0 {
                errors.push(format!(
                    "{label}.slab_thickness_m must be finite and positive"
                ));
            }
        } else if self.slice_mode == TextureSliceModeIR::SlabAverage {
            errors.push(format!(
                "{label}.slab_thickness_m is required when slice_mode='slab_average'"
            ));
        }

        if let Some(region_id) = &self.region_id {
            if region_id.trim().is_empty() {
                errors.push(format!("{label}.region_id must not be empty when specified"));
            }
        }
        if let Some(mask_id) = &self.mask_id {
            if mask_id.trim().is_empty() {
                errors.push(format!("{label}.mask_id must not be empty when specified"));
            }
        }
        if let Some(roi) = &self.roi_bounds_m {
            roi.validate(label, errors);
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TextureMonitorIR {
    pub monitor_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_id: Option<String>,
    #[serde(default)]
    pub support: TextureMonitorSupportIR,
    #[serde(alias = "every_seconds")]
    pub every_s: f64,
    #[serde(default)]
    pub storage_policy: TextureStoragePolicyIR,
    #[serde(default)]
    pub texture_family: TextureFamilyIR,
    #[serde(default)]
    pub analysis_device: TextureAnalysisDeviceIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<Map<String, Value>>,
}

impl TextureMonitorIR {
    pub fn validate_structural(&self, label: &str, errors: &mut Vec<String>) {
        if self.monitor_id.trim().is_empty() {
            errors.push(format!("{label}.monitor_id must not be empty"));
        }
        if self.name.trim().is_empty() {
            errors.push(format!("{label}.name must not be empty"));
        }
        if let Some(stage_id) = &self.stage_id {
            if stage_id.trim().is_empty() {
                errors.push(format!("{label}.stage_id must not be empty when specified"));
            }
        }
        if let Some(object_id) = &self.object_id {
            if object_id.trim().is_empty() {
                errors.push(format!("{label}.object_id must not be empty when specified"));
            }
        }
        if !self.every_s.is_finite() || self.every_s <= 0.0 {
            errors.push(format!(
                "{label} ('{}') must have finite positive every_s (got {})",
                self.monitor_id, self.every_s
            ));
        }
        self.support
            .validate(&format!("{label}.support"), errors);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OutputIR;

    #[test]
    fn texture_monitor_output_round_trips_python_wire_shape_and_minimal_payload() {
        let python_wire = serde_json::json!({
            "kind": "texture_monitor",
            "monitor_id": "tex-1",
            "name": "tex",
            "stage_id": "run",
            "object_id": "film",
            "support": {
                "plane": "xy",
                "slice_mode": "midplane",
                "slice_coordinate_m": null,
                "layer_index": null,
                "slab_thickness_m": null,
                "region_id": null,
                "mask_id": null,
                "roi_bounds_m": null
            },
            "every_s": 1.0e-11,
            "storage_policy": "replayable",
            "texture_family": "auto",
            "analysis_device": "cpu",
            "config": {"min_abs_mz": 0.5}
        });
        let parsed: OutputIR =
            serde_json::from_value(python_wire).expect("Python TextureMonitor JSON must deserialize");
        let OutputIR::TextureMonitor(ref monitor) = parsed else {
            panic!("expected OutputIR::TextureMonitor");
        };
        assert_eq!(monitor.monitor_id, "tex-1");
        assert_eq!(monitor.name, "tex");
        assert_eq!(monitor.stage_id.as_deref(), Some("run"));
        assert_eq!(monitor.object_id.as_deref(), Some("film"));
        assert_eq!(monitor.support.plane, TextureMonitorPlaneIR::Xy);
        assert_eq!(monitor.support.slice_mode, TextureSliceModeIR::Midplane);
        assert_eq!(monitor.every_s, 1.0e-11);
        assert_eq!(monitor.storage_policy, TextureStoragePolicyIR::Replayable);
        assert_eq!(monitor.texture_family, TextureFamilyIR::Auto);
        assert_eq!(monitor.analysis_device, TextureAnalysisDeviceIR::Cpu);

        let serialized = serde_json::to_value(&parsed).expect("TextureMonitor must serialize");
        assert_eq!(serialized["kind"], "texture_monitor");
        let roundtrip: OutputIR =
            serde_json::from_value(serialized).expect("TextureMonitor must round-trip");
        assert_eq!(roundtrip, parsed);

        // Minimal payload with defaults
        let minimal: OutputIR = serde_json::from_value(serde_json::json!({
            "kind": "texture_monitor",
            "monitor_id": "tex-min",
            "name": "Minimal",
            "every_s": 5.0e-12
        }))
        .expect("minimal TextureMonitor JSON must deserialize");
        if let OutputIR::TextureMonitor(min_mon) = minimal {
            assert_eq!(min_mon.support.plane, TextureMonitorPlaneIR::Auto);
            assert_eq!(min_mon.support.slice_mode, TextureSliceModeIR::Midplane);
            assert_eq!(min_mon.storage_policy, TextureStoragePolicyIR::Replayable);
            assert_eq!(min_mon.texture_family, TextureFamilyIR::Auto);
            assert_eq!(min_mon.analysis_device, TextureAnalysisDeviceIR::Cpu);
        } else {
            panic!("expected OutputIR::TextureMonitor");
        }
    }
}
