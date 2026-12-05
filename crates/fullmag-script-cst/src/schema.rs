//! Single-source `dsl_schema.v1` model, deserialization, quantity-catalog enrichment,
//! and command/attribute/alias resolution helpers.

use std::collections::BTreeMap;

use fullmag_quantities::{quantity_catalog, quantity_spec, QuantitySpec};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

pub const DSL_SCHEMA_VERSION_V1: &str = "dsl_schema.v1";

fn default_schema_version() -> String {
    DSL_SCHEMA_VERSION_V1.to_string()
}

fn default_param_kind() -> String {
    "positional_or_keyword".to_string()
}

fn default_group_mode() -> String {
    "one_of".to_string()
}

/// Canonical quantity entry projected dynamically from `fullmag_quantities::quantity_catalog()`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct QuantitySchemaEntry {
    pub id: String,
    pub label: String,
    pub description: String,
    pub shape: String,
    pub unit: String,
    pub location: String,
    pub domain: String,
    pub n_comp: u8,
    pub ui_exposed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick_access_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scalar_metric_key: Option<String>,
    pub supports_history: bool,
    pub supports_export: bool,
}

impl From<&QuantitySpec> for QuantitySchemaEntry {
    fn from(spec: &QuantitySpec) -> Self {
        Self {
            id: spec.id.as_str().to_string(),
            label: spec.label.to_string(),
            description: spec.description.to_string(),
            shape: spec.shape.as_str().to_string(),
            unit: spec.unit.to_string(),
            location: spec.location.as_str().to_string(),
            domain: spec.domain.as_str().to_string(),
            n_comp: spec.n_comp,
            ui_exposed: spec.ui_exposed,
            quick_access_label: spec.quick_access_label.map(str::to_string),
            scalar_metric_key: spec.scalar_metric_key.map(str::to_string),
            supports_history: spec.supports_history,
            supports_export: spec.supports_export,
        }
    }
}

/// Specification for one parameter of a Fullmag Python DSL command.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct ParamSpec {
    pub name: String,
    #[serde(default = "default_param_kind")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotation: Option<String>,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_repr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quantity_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default)]
    pub exclusive_min: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias_of: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene_field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem_ir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meaning: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation: Option<String>,
}

/// Specification for one Fullmag Python DSL command (method or constructor).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct CommandSpec {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(default)]
    pub domain: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub surface: Vec<String>,
    #[serde(default)]
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub params: Vec<ParamSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub param_groups: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc_path: Option<String>,
}

/// Specification for one mutable attribute on a Fullmag handle (e.g. `MagnetHandle.Ms`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct AttributeSpec {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub owner: String,
    #[serde(default)]
    pub domain: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quantity_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default)]
    pub exclusive_min: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene_field: Option<String>,
    #[serde(default)]
    pub summary: String,
}

/// Specification for polymorphic parameter groups or mutually exclusive alias sets
/// (e.g. `Box`, `b_ext`, `solver`, `add_relax`, `Demag`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct ParamGroupSpec {
    #[serde(default)]
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default)]
    pub label: String,
    #[serde(default = "default_group_mode")]
    pub mode: String,
    #[serde(default)]
    pub params: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Named enumeration specification (promoted from `SUPPORTED_*` / `Literal[...]`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct EnumSpec {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub values: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Single-source `dsl_schema.v1` catalog deserialized from Python introspection and
/// enriched dynamically with the canonical `fullmag_quantities` catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct DslSchema {
    #[serde(default = "default_schema_version")]
    pub schema_version: String,
    #[serde(default)]
    pub schema_sha256: String,
    #[serde(default, deserialize_with = "deserialize_commands_map")]
    pub commands: BTreeMap<String, CommandSpec>,
    #[serde(default, deserialize_with = "deserialize_attributes_map")]
    pub attributes: BTreeMap<String, AttributeSpec>,
    #[serde(default, deserialize_with = "deserialize_enums_map")]
    pub enums: BTreeMap<String, EnumSpec>,
    #[serde(default, deserialize_with = "deserialize_param_groups_map")]
    pub param_groups: BTreeMap<String, Vec<ParamGroupSpec>>,
    #[serde(default)]
    pub quantities: Vec<QuantitySchemaEntry>,
}

impl Default for DslSchema {
    fn default() -> Self {
        Self {
            schema_version: DSL_SCHEMA_VERSION_V1.to_string(),
            schema_sha256: String::new(),
            commands: BTreeMap::new(),
            attributes: BTreeMap::new(),
            enums: BTreeMap::new(),
            param_groups: BTreeMap::new(),
            quantities: Vec::new(),
        }
    }
}

impl DslSchema {
    /// Returns an empty `DslSchema` populated with the canonical `fullmag_quantities` catalog.
    pub fn empty_with_quantities() -> Self {
        let mut schema = Self::default();
        schema.enrich_with_quantity_catalog();
        schema
    }

    /// Deserializes `dsl_schema.v1` JSON without mutating its contents.
    pub fn from_json_str(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }

    /// Deserializes `dsl_schema.v1` JSON and enriches it with the canonical
    /// `fullmag_quantities::quantity_catalog()` metadata.
    pub fn from_json_str_enriched(json: &str) -> Result<Self, serde_json::Error> {
        let mut schema = Self::from_json_str(json)?;
        schema.enrich_with_quantity_catalog();
        Ok(schema)
    }

    /// Projects all entries from `fullmag_quantities::quantity_catalog()` without
    /// hardcoding any catalog size.
    pub fn canonical_quantity_catalog() -> Vec<QuantitySchemaEntry> {
        quantity_catalog()
            .iter()
            .map(QuantitySchemaEntry::from)
            .collect()
    }

    /// Enriches `self.quantities` and any `ParamSpec`/`AttributeSpec` referencing a
    /// canonical quantity ID from `fullmag_quantities::quantity_catalog()`.
    pub fn enrich_with_quantity_catalog(&mut self) {
        self.quantities = Self::canonical_quantity_catalog();

        for command in self.commands.values_mut() {
            for param in &mut command.params {
                if param.unit.is_none() {
                    if let Some(spec) = param
                        .quantity_id
                        .as_deref()
                        .and_then(quantity_spec)
                        .or_else(|| quantity_spec(&param.name))
                    {
                        param.unit = Some(spec.unit.to_string());
                    }
                }
            }
        }

        for attr in self.attributes.values_mut() {
            if attr.unit.is_none() {
                if let Some(spec) = attr
                    .quantity_id
                    .as_deref()
                    .and_then(quantity_spec)
                    .or_else(|| quantity_spec(&attr.name))
                {
                    attr.unit = Some(spec.unit.to_string());
                }
            }
        }
    }

    /// Resolves a callee expression (e.g. `"study.stages.add_run"`, `"my_study.engine"`,
    /// `"layer.mesh"`, `"fullmag.Box"`, `"fm.Box"`) against the schema.
    pub fn resolve_command(
        &self,
        callee: &str,
        fm_alias: &str,
        study_var: Option<&str>,
    ) -> Option<&CommandSpec> {
        if self.commands.is_empty() {
            return None;
        }
        let is_chained = callee.trim().starts_with('.');
        let trimmed = callee.trim().trim_start_matches('.');
        if trimmed.is_empty() {
            return None;
        }

        // 0. Chained method calls (e.g. `.tableautosave(...)`, `.translate(...)`, `.autosave(...)`)
        //    resolve against chained builder/geometry/texture/material owners BEFORE global `fm.*`.
        if is_chained && !trimmed.contains('.') {
            for owner in [
                "RelaxStageBuilder",
                "RunStageBuilder",
                "Geometry",
                "PresetTexture",
                "PublishedMaterialVersion",
                "GeometryMeshHandle",
                "MagnetHandle",
            ] {
                let key = format!("{owner}.{trimmed}");
                if let Some(spec) = self.commands.get(&key) {
                    return Some(spec);
                }
            }
        }

        // 1. Exact key match (zero allocation).
        if let Some(spec) = self.commands.get(trimmed) {
            return Some(spec);
        }

        // 2. Normalize custom module/study variable prefixes (`fullmag.` -> `fm.`, `<study_var>.` -> `study.`).
        let mut buf = String::with_capacity(trimmed.len() + 20);
        let fm_rest = trimmed
            .strip_prefix(fm_alias)
            .and_then(|s| s.strip_prefix('.'))
            .or_else(|| trimmed.strip_prefix("fullmag."));
        if let Some(rest) = fm_rest {
            buf.clear();
            buf.push_str("fm.");
            buf.push_str(rest);
            if let Some(spec) = self.commands.get(&buf) {
                return Some(spec);
            }
            if let Some(spec) = self.commands.get(rest) {
                return Some(spec);
            }
        }
        let study_rest = study_var.and_then(|study| {
            trimmed
                .strip_prefix(study)
                .and_then(|s| s.strip_prefix('.'))
        });
        if let Some(rest) = study_rest {
            buf.clear();
            buf.push_str("study.");
            buf.push_str(rest);
            if let Some(spec) = self.commands.get(&buf) {
                return Some(spec);
            }
            buf.clear();
            buf.push_str("StudyBuilder.");
            buf.push_str(rest);
            if let Some(spec) = self.commands.get(&buf) {
                return Some(spec);
            }
        }

        // 3. Explicit alias match (skipping commands without aliases).
        for spec in self.commands.values() {
            if spec.aliases.is_empty() {
                continue;
            }
            if spec.aliases.iter().any(|alias| {
                if alias == trimmed {
                    return true;
                }
                if let Some(rest) = fm_rest {
                    if alias == rest
                        || alias
                            .strip_prefix("fm.")
                            .is_some_and(|r| r == rest)
                    {
                        return true;
                    }
                }
                if let Some(rest) = study_rest {
                    if alias
                        .strip_prefix("study.")
                        .or_else(|| alias.strip_prefix("StudyBuilder."))
                        .is_some_and(|r| r == rest)
                    {
                        return true;
                    }
                }
                false
            }) {
                return Some(spec);
            }
        }

        // 4. Dotted suffix match for arbitrary handle variables (e.g. `waveguide.mesh.size_field`
        //    -> `GeometryMeshHandle.size_field`, `film.mesh(...)` -> `GeometryMeshHandle.configure`,
        //    `study.airbox.visualization(...)` -> `study.airbox.visualization`).
        if let Some((before_leaf, leaf)) = trimmed.rsplit_once('.') {
            // Sub-handle namespace routing (exact owner prefix match before generic fallbacks).
            if (before_leaf.ends_with(".airbox") || before_leaf == "airbox")
                && leaf == "visualization"
            {
                if let Some(spec) = self.commands.get("study.airbox.visualization") {
                    return Some(spec);
                }
            }
            for (sub_suffix, canonical_prefix) in [
                ("monitors", "study.monitors."),
                ("field_drives", "study.field_drives."),
                ("terms", "study.terms."),
                ("couplings", "study.couplings."),
                ("acoustic_drives", "study.acoustic_drives."),
                ("stages", "study.stages."),
                ("universe", "study.universe."),
                ("airbox", "study.airbox."),
                ("add_simpleantenna", "study.add_simpleantenna."),
                ("mechanical_bc", "MechanicalBoundaryHandle."),
                ("alpha", "AlphaControl."),
                ("m", "MagnetizationHandle."),
            ] {
                if before_leaf == sub_suffix
                    || before_leaf
                        .strip_suffix(sub_suffix)
                        .is_some_and(|p| p.ends_with('.'))
                {
                    buf.clear();
                    buf.push_str(canonical_prefix);
                    buf.push_str(leaf);
                    if let Some(spec) = self.commands.get(&buf) {
                        return Some(spec);
                    }
                }
            }

            // `film.mesh(...)` / `body.mesh(...)` -> `GeometryMeshHandle.configure` (54 params)
            // instead of falling through to `ObjectRegion.mesh` (4 params).
            if leaf == "mesh" {
                let is_region_like = before_leaf.contains(".regions")
                    || before_leaf.starts_with("reg")
                    || before_leaf.ends_with("_region");
                if !is_region_like {
                    if let Some(spec) = self.commands.get("GeometryMeshHandle.configure") {
                        return Some(spec);
                    }
                }
            }

            // Try matching `*.mesh.<method>` first when present.
            if before_leaf.ends_with(".mesh") || before_leaf == "mesh" {
                buf.clear();
                buf.push_str("GeometryMeshHandle.");
                buf.push_str(leaf);
                if let Some(spec) = self.commands.get(&buf) {
                    return Some(spec);
                }
                buf.clear();
                buf.push_str(".mesh.");
                buf.push_str(leaf);
                if let Some(spec) = self
                    .commands
                    .iter()
                    .find(|(k, _)| k.ends_with(&buf))
                    .map(|(_, v)| v)
                {
                    return Some(spec);
                }
            }

            // Check known handle/study prefixes in priority order (reusing one buffer).
            for prefix in [
                "MagnetHandle",
                "SolidHandle",
                "GeometryMeshHandle",
                "RelaxStageBuilder",
                "RunStageBuilder",
                "Geometry",
                "PresetTexture",
                "PublishedMaterialVersion",
                "study",
                "study.stages",
                "study.universe",
                "ObjectRegion",
            ] {
                buf.clear();
                buf.push_str(prefix);
                buf.push('.');
                buf.push_str(leaf);
                if let Some(spec) = self.commands.get(&buf) {
                    return Some(spec);
                }
            }

            // Fallback: unique command with matching `spec.name == leaf` (skipping `fm.*` top-level
            // constructors when called on an unrelated receiver unless uniquely owned).
            let mut matched: Option<&CommandSpec> = None;
            let mut count = 0usize;
            for spec in self.commands.values() {
                if spec.name == leaf {
                    matched = Some(spec);
                    count += 1;
                    if count > 1 {
                        break;
                    }
                }
            }
            if count == 1 {
                return matched;
            }
        } else {
            // Bare call name (e.g. `Box(...)` imported via `from fullmag import Box`).
            // Only match `fm.<trimmed>` or explicit top-level aliases — never arbitrary handle
            // methods like `build()` -> `GeometryMeshHandle.build`.
            buf.clear();
            buf.push_str("fm.");
            buf.push_str(trimmed);
            if let Some(spec) = self.commands.get(&buf) {
                return Some(spec);
            }
            for spec in self.commands.values() {
                if spec.aliases.iter().any(|a| a == trimmed) {
                    return Some(spec);
                }
            }
        }

        None
    }

    /// Resolves a handle attribute assignment (e.g. `layer.Ms` -> `MagnetHandle.Ms`).
    pub fn resolve_attribute(
        &self,
        owner_hint: Option<&str>,
        attr_name: &str,
    ) -> Option<&AttributeSpec> {
        if self.attributes.is_empty() {
            return None;
        }
        let mut buf = String::with_capacity(attr_name.len() + 32);
        if let Some(owner) = owner_hint {
            buf.push_str(owner);
            buf.push('.');
            buf.push_str(attr_name);
            if let Some(spec) = self.attributes.get(&buf) {
                return Some(spec);
            }
        }
        if let Some(spec) = self.attributes.get(attr_name) {
            return Some(spec);
        }
        for owner in [
            "MagnetHandle",
            "SolidHandle",
            "ObjectRegionMaterialProxy",
            "ObjectRegion",
            "StudyBuilder",
        ] {
            buf.clear();
            buf.push_str(owner);
            buf.push('.');
            buf.push_str(attr_name);
            if let Some(spec) = self.attributes.get(&buf) {
                return Some(spec);
            }
        }
        self.attributes
            .values()
            .find(|spec| spec.name == attr_name)
    }

    /// Resolves enum choices for a parameter, falling back to `choices_ref`.
    pub fn resolve_param_choices(&self, param: &ParamSpec) -> Vec<Value> {
        if !param.choices.is_empty() {
            return param.choices.clone();
        }
        if let Some(enum_key) = param.choices_ref.as_deref() {
            if let Some(enum_spec) = self.enums.get(enum_key) {
                return enum_spec.values.clone();
            }
        }
        Vec::new()
    }

    /// Returns all known parameter aliases for `param_name` on a command, including
    /// both `dsl_schema.v1` `alias_of` links and canonical Fullmag alias pairs.
    pub fn param_aliases_for<'a>(
        &'a self,
        command: Option<&'a CommandSpec>,
        param_name: &str,
    ) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        if let Some(cmd) = command {
            let canonical = cmd
                .params
                .iter()
                .find(|p| p.name == param_name)
                .and_then(|p| p.alias_of.as_deref())
                .unwrap_or(param_name);

            for p in &cmd.params {
                if p.name != param_name
                    && (p.name == canonical || p.alias_of.as_deref() == Some(canonical))
                {
                    out.push(p.name.clone());
                }
            }
        }

        for &(a, b) in CANONICAL_PARAM_ALIAS_PAIRS {
            if param_name == a && !out.iter().any(|x| x == b) {
                out.push(b.to_string());
            } else if param_name == b && !out.iter().any(|x| x == a) {
                out.push(a.to_string());
            }
        }
        out
    }
}

/// Canonical Fullmag parameter alias pairs guarded by ADR 0091 / Review Focus #2.
pub const CANONICAL_PARAM_ALIAS_PAIRS: &[(&str, &str)] = &[
    ("dt", "fix_dt"),
    ("tolA", "tolT"),
    ("hmax", "maximum_element_size"),
    ("hmin", "minimum_element_size"),
];

// ── Flexible serde deserializers (canonical maps OR list/shorthand payloads) ──

fn deserialize_commands_map<'de, D>(
    deserializer: D,
) -> Result<BTreeMap<String, CommandSpec>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum CommandsWire {
        Map(BTreeMap<String, CommandSpec>),
        List(Vec<CommandSpec>),
    }

    match Option::<CommandsWire>::deserialize(deserializer)? {
        None => Ok(BTreeMap::new()),
        Some(CommandsWire::Map(mut map)) => {
            for (key, spec) in &mut map {
                if spec.id.is_empty() {
                    spec.id = key.clone();
                }
                if spec.name.is_empty() {
                    spec.name = key.rsplit('.').next().unwrap_or(key).to_string();
                }
            }
            Ok(map)
        }
        Some(CommandsWire::List(list)) => {
            let mut map = BTreeMap::new();
            for mut spec in list {
                let key = if !spec.id.is_empty() {
                    spec.id.clone()
                } else {
                    spec.name.clone()
                };
                if spec.id.is_empty() {
                    spec.id = key.clone();
                }
                if spec.name.is_empty() {
                    spec.name = key.rsplit('.').next().unwrap_or(&key).to_string();
                }
                if !key.is_empty() {
                    map.insert(key, spec);
                }
            }
            Ok(map)
        }
    }
}

fn deserialize_attributes_map<'de, D>(
    deserializer: D,
) -> Result<BTreeMap<String, AttributeSpec>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum AttributesWire {
        Map(BTreeMap<String, AttributeSpec>),
        List(Vec<AttributeSpec>),
    }

    match Option::<AttributesWire>::deserialize(deserializer)? {
        None => Ok(BTreeMap::new()),
        Some(AttributesWire::Map(mut map)) => {
            for (key, spec) in &mut map {
                if spec.id.is_empty() {
                    spec.id = key.clone();
                }
                if spec.name.is_empty() {
                    spec.name = key.rsplit('.').next().unwrap_or(key).to_string();
                }
            }
            Ok(map)
        }
        Some(AttributesWire::List(list)) => {
            let mut map = BTreeMap::new();
            for mut spec in list {
                let key = if !spec.id.is_empty() {
                    spec.id.clone()
                } else if !spec.owner.is_empty() && !spec.name.is_empty() {
                    format!("{}.{}", spec.owner, spec.name)
                } else {
                    spec.name.clone()
                };
                if spec.id.is_empty() {
                    spec.id = key.clone();
                }
                if spec.name.is_empty() {
                    spec.name = key.rsplit('.').next().unwrap_or(&key).to_string();
                }
                if !key.is_empty() {
                    map.insert(key, spec);
                }
            }
            Ok(map)
        }
    }
}

fn deserialize_enums_map<'de, D>(deserializer: D) -> Result<BTreeMap<String, EnumSpec>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum EnumEntryWire {
        Full(EnumSpec),
        Values(Vec<Value>),
    }

    let raw = Option::<BTreeMap<String, EnumEntryWire>>::deserialize(deserializer)?;
    let mut map = BTreeMap::new();
    if let Some(entries) = raw {
        for (key, entry) in entries {
            let mut spec = match entry {
                EnumEntryWire::Full(spec) => spec,
                EnumEntryWire::Values(values) => EnumSpec {
                    id: key.clone(),
                    values,
                    labels: BTreeMap::new(),
                    description: None,
                },
            };
            if spec.id.is_empty() {
                spec.id = key.clone();
            }
            map.insert(key, spec);
        }
    }
    Ok(map)
}

fn deserialize_param_groups_map<'de, D>(
    deserializer: D,
) -> Result<BTreeMap<String, Vec<ParamGroupSpec>>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum GroupValueWire {
        Many(Vec<ParamGroupSpec>),
        One(ParamGroupSpec),
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum ParamGroupsWire {
        Map(BTreeMap<String, GroupValueWire>),
        List(Vec<ParamGroupSpec>),
    }

    match Option::<ParamGroupsWire>::deserialize(deserializer)? {
        None => Ok(BTreeMap::new()),
        Some(ParamGroupsWire::Map(entries)) => {
            let mut map = BTreeMap::new();
            for (key, val) in entries {
                let mut groups = match val {
                    GroupValueWire::Many(v) => v,
                    GroupValueWire::One(g) => vec![g],
                };
                for g in &mut groups {
                    if g.id.is_empty() {
                        g.id = key.clone();
                    }
                }
                map.insert(key, groups);
            }
            Ok(map)
        }
        Some(ParamGroupsWire::List(list)) => {
            let mut map: BTreeMap<String, Vec<ParamGroupSpec>> = BTreeMap::new();
            for group in list {
                let key = group
                    .command
                    .clone()
                    .unwrap_or_else(|| group.id.clone());
                map.entry(key).or_default().push(group);
            }
            Ok(map)
        }
    }
}
