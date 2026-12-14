// Typed, versioned game configuration (VANGERS-GAMECONFIG/4).
//
// The server stores the host's declarative configuration, compares it and
// serves it. It interprets only `slots`, `access` and `default_access` to
// enforce authority for replicated objects. Settings schema/values and the
// aggregate mod hashes are stored and relayed, never executed.

use crate::game::{Config, GameMode, Type};

pub const CAPABILITY: &[u8] = b"VANGERS-GAMECONFIG/4";
pub const VERSION: u16 = 4;
pub const MAX_SLOTS: usize = 64;
pub const MAX_SETTINGS: usize = 64;
pub const MAX_NAME_LEN: usize = 64;
pub const MAX_OBJECT_NAME_LEN: usize = 96;
pub const MAX_TEXT_LEN: usize = 256;

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldValue {
    Int(i64),
    Bool(bool),
    Text(String),
}

impl FieldValue {
    pub fn type_tag(&self) -> u8 {
        match self {
            Self::Int(_) => 1,
            Self::Bool(_) => 2,
            Self::Text(_) => 3,
        }
    }

    pub fn as_i64(&self) -> i64 {
        match self {
            Self::Int(value) => *value,
            Self::Bool(value) => i64::from(*value),
            Self::Text(_) => 0,
        }
    }

    pub fn as_text(&self) -> &str {
        match self {
            Self::Text(value) => value,
            _ => "",
        }
    }
}

/// Shared typed property value carried by a replicated object and by the
/// declarative settings value type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameConfigField {
    pub name: String,
    pub value: FieldValue,
}

/// Who may create/update/delete a replicated object of the declared slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Create by any player; update/delete by the object owner.
    Owner = 1,
    /// Only the client that configured the game.
    Host = 2,
    /// Any client in the game.
    Everyone = 3,
}

impl Access {
    pub fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            1 => Some(Self::Owner),
            2 => Some(Self::Host),
            3 => Some(Self::Everyone),
            _ => None,
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "owner" | "self" => Some(Self::Owner),
            "host" => Some(Self::Host),
            "everyone" | "shared" => Some(Self::Everyone),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Host => "host",
            Self::Everyone => "everyone",
        }
    }

    pub fn tag(self) -> u8 {
        self as u8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameOperation {
    Create,
    Update,
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameConfigSlot {
    pub slot: String,
    pub object_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameConfigAccess {
    pub slot: String,
    pub create: Access,
    pub update: Access,
    pub delete: Access,
}

impl GameConfigAccess {
    pub fn uniform(slot: impl Into<String>, access: Access) -> Self {
        Self {
            slot: slot.into(),
            create: access,
            update: access,
            delete: access,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameConfigSettingSchema {
    pub name: String,
    pub field_type: u8,
    pub min_value: i64,
    pub max_value: i64,
    pub max_text: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameConfigSettingValue {
    pub name: String,
    pub field_type: u8,
    pub int_value: i64,
    pub text_value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameConfig {
    pub mode_name: String,
    pub mode_version: u16,
    pub slots: Vec<GameConfigSlot>,
    pub access: Vec<GameConfigAccess>,
    pub default_access: Access,
    pub settings_schema: Vec<GameConfigSettingSchema>,
    pub settings_values: Vec<GameConfigSettingValue>,
    pub mod_schema_hash: u64,
    pub behavior_hash: u64,
    /// Derived from the normalized payload; not serialized.
    pub rules_hash: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, ::thiserror::Error)]
pub enum GameConfigError {
    #[error("game config payload is too small")]
    TooSmall,
    #[error("unsupported game config version {0}; expected {VERSION}")]
    UnsupportedVersion(u16),
    #[error("game config: {0}")]
    Invalid(String),
    #[error("game config has trailing bytes")]
    TrailingBytes,
}

fn is_safe_text(text: &str, max: usize) -> bool {
    text.len() <= max && !text.as_bytes().contains(&0)
}

fn value_type_valid(tag: u8) -> bool {
    matches!(tag, 1 | 2 | 3)
}

fn push_string(out: &mut Vec<u8>, value: &str) {
    out.extend_from_slice(&(value.len() as u16).to_le_bytes());
    out.extend_from_slice(value.as_bytes());
}

fn hash_bytes(hash: &mut u64, bytes: &[u8]) {
    for byte in bytes {
        *hash ^= u64::from(*byte);
        *hash = hash.wrapping_mul(FNV_PRIME);
    }
}

fn hash_u8(hash: &mut u64, value: u8) {
    hash_bytes(hash, &[value]);
}

fn hash_u16(hash: &mut u64, value: u16) {
    hash_bytes(hash, &value.to_le_bytes());
}

fn hash_u64(hash: &mut u64, value: u64) {
    hash_bytes(hash, &value.to_le_bytes());
}

fn hash_i64(hash: &mut u64, value: i64) {
    hash_u64(hash, value as u64);
}

fn hash_string(hash: &mut u64, value: &str) {
    hash_u16(hash, value.len() as u16);
    hash_bytes(hash, value.as_bytes());
}

fn add_legacy_setting(
    settings_schema: &mut Vec<GameConfigSettingSchema>,
    settings_values: &mut Vec<GameConfigSettingValue>,
    name: &str,
    value: i64,
) {
    settings_schema.push(GameConfigSettingSchema {
        name: name.to_owned(),
        field_type: 1,
        min_value: 0,
        max_value: 0,
        max_text: MAX_TEXT_LEN as u16,
    });
    settings_values.push(GameConfigSettingValue {
        name: name.to_owned(),
        field_type: 1,
        int_value: value,
        text_value: String::new(),
    });
}

fn mode_name_for(config: &Config) -> &'static str {
    match config.get_gametype() {
        Type::VAN_WAR => "van_war",
        Type::MECHOSOMA => "mechosoma",
        Type::PASSEMBLOSS => "passembloss",
        Type::MIR_RAGE => "mir_rage",
        Type::HUNTAGE => "huntage",
        Type::MUSTODONT => "mustodont",
        Type::UNCONFIGURED => "unconfigured",
    }
}

/// Canonical object name used to match mode slots. The client accepts the
/// short `mod:leaf` form and the canonical `mod:object/leaf` form.
pub fn canonical_object_name(name: &str) -> String {
    let Some(colon) = name.find(':') else {
        return name.to_owned();
    };
    if name[colon + 1..].contains('/') {
        return name.to_owned();
    }
    format!("{}object/{}", &name[..=colon], &name[colon + 1..])
}

impl GameConfig {
    pub fn from_legacy(config: &Config) -> Self {
        let mut settings_schema = Vec::new();
        let mut settings_values = Vec::new();
        add_legacy_setting(
            &mut settings_schema,
            &mut settings_values,
            "artefacts_using",
            i64::from(config.artefacts_using),
        );
        add_legacy_setting(
            &mut settings_schema,
            &mut settings_values,
            "color",
            i64::from(config.color),
        );
        add_legacy_setting(
            &mut settings_schema,
            &mut settings_values,
            "in_escave_time",
            i64::from(config.in_escave_time),
        );
        add_legacy_setting(
            &mut settings_schema,
            &mut settings_values,
            "initial_cash",
            i64::from(config.initial_cash),
        );

        match &config.game_type {
            GameMode::VanWar(mode) => {
                add_legacy_setting(
                    &mut settings_schema,
                    &mut settings_values,
                    "nascency",
                    i64::from(mode.nascency),
                );
                add_legacy_setting(
                    &mut settings_schema,
                    &mut settings_values,
                    "team_mode",
                    i64::from(mode.team_mode),
                );
                add_legacy_setting(
                    &mut settings_schema,
                    &mut settings_values,
                    "world_access",
                    i64::from(mode.world_access),
                );
                add_legacy_setting(
                    &mut settings_schema,
                    &mut settings_values,
                    "max_kills",
                    i64::from(mode.max_kills),
                );
                add_legacy_setting(
                    &mut settings_schema,
                    &mut settings_values,
                    "max_time",
                    i64::from(mode.max_time),
                );
            }
            GameMode::Mechosoma(mode) => {
                add_legacy_setting(
                    &mut settings_schema,
                    &mut settings_values,
                    "world",
                    i64::from(mode.world),
                );
                add_legacy_setting(
                    &mut settings_schema,
                    &mut settings_values,
                    "product_quantity1",
                    i64::from(mode.product_quantity1),
                );
                add_legacy_setting(
                    &mut settings_schema,
                    &mut settings_values,
                    "product_quantity2",
                    i64::from(mode.product_quantity2),
                );
                add_legacy_setting(
                    &mut settings_schema,
                    &mut settings_values,
                    "one_at_a_time",
                    i64::from(mode.one_at_a_time),
                );
                add_legacy_setting(
                    &mut settings_schema,
                    &mut settings_values,
                    "team_mode",
                    i64::from(mode.team_mode),
                );
            }
            GameMode::Passembloss(mode) => {
                add_legacy_setting(
                    &mut settings_schema,
                    &mut settings_values,
                    "checkpoints_number",
                    i64::from(mode.checkpoints_number),
                );
                add_legacy_setting(
                    &mut settings_schema,
                    &mut settings_values,
                    "random_escave",
                    i64::from(mode.random_escave),
                );
            }
            GameMode::Mustodont(mode) => {
                add_legacy_setting(
                    &mut settings_schema,
                    &mut settings_values,
                    "unique_mechos_name",
                    i64::from(mode.unique_mechos_name),
                );
                add_legacy_setting(
                    &mut settings_schema,
                    &mut settings_values,
                    "team_mode",
                    i64::from(mode.team_mode),
                );
            }
            GameMode::Huntage | GameMode::MirRage => {}
        }

        let mut result = Self {
            mode_name: mode_name_for(config).to_owned(),
            mode_version: 1,
            slots: Vec::new(),
            access: Vec::new(),
            default_access: Access::Owner,
            settings_schema,
            settings_values,
            mod_schema_hash: 0,
            behavior_hash: 0,
            rules_hash: 0,
        };
        result.finalize();
        result
    }

    /// Sorts all declarative lists and recomputes the local `rules_hash`.
    pub fn finalize(&mut self) {
        self.slots.sort_by(|a, b| a.slot.cmp(&b.slot));
        self.access.sort_by(|a, b| a.slot.cmp(&b.slot));
        self.settings_schema.sort_by(|a, b| a.name.cmp(&b.name));
        self.settings_values.sort_by(|a, b| a.name.cmp(&b.name));
        self.rules_hash = compute_rules_hash(self);
    }

    pub fn same_content(&self, other: &Self) -> bool {
        self.rules_hash == other.rules_hash
            && self.mode_name == other.mode_name
            && self.mode_version == other.mode_version
            && self.slots == other.slots
            && self.access == other.access
            && self.default_access == other.default_access
            && self.settings_schema == other.settings_schema
            && self.settings_values == other.settings_values
            && self.mod_schema_hash == other.mod_schema_hash
            && self.behavior_hash == other.behavior_hash
    }

    /// True when the config relies on the mod protocol fields that legacy
    /// clients cannot understand.
    pub fn requires_mod_capability(&self) -> bool {
        self.mod_schema_hash != 0
            || self.behavior_hash != 0
            || !self.slots.is_empty()
            || !self.access.is_empty()
    }

    /// Declared access rule for a type/operation, falling back to
    /// `default_access` for side-mod types without a slot.
    pub fn effective_access(&self, object_name: &str, operation: GameOperation) -> Access {
        let canonical = canonical_object_name(object_name);
        let mut rule_slot: Option<&str> = None;
        for entry in &self.slots {
            if canonical_object_name(&entry.object_name) == canonical {
                rule_slot = Some(entry.slot.as_str());
                break;
            }
        }
        if let Some(slot) = rule_slot {
            if let Some(rule) = self.access.iter().find(|rule| rule.slot == slot) {
                return match operation {
                    GameOperation::Create => rule.create,
                    GameOperation::Update => rule.update,
                    GameOperation::Delete => rule.delete,
                };
            }
        }
        self.default_access
    }

    /// Resolves the declared slot/access policy for an object type name and
    /// caller. A type that is not declared in any slot uses default_access.
    pub fn allows(
        &self,
        object_name: &str,
        operation: GameOperation,
        is_host: bool,
        is_owner: bool,
    ) -> bool {
        match self.effective_access(object_name, operation) {
            Access::Owner => operation == GameOperation::Create || is_owner,
            Access::Host => is_host,
            Access::Everyone => true,
        }
    }

    pub fn validate(&self) -> Result<(), GameConfigError> {
        if self.mode_name.is_empty() || !is_safe_text(&self.mode_name, MAX_NAME_LEN) {
            return Err(GameConfigError::Invalid(format!(
                "mode name `{}` is empty or too long",
                self.mode_name
            )));
        }
        if self.slots.len() > MAX_SLOTS {
            return Err(GameConfigError::Invalid(format!(
                "too many slots: {}",
                self.slots.len()
            )));
        }
        if self.access.len() > MAX_SLOTS {
            return Err(GameConfigError::Invalid(format!(
                "too many access rules: {}",
                self.access.len()
            )));
        }
        if self.settings_schema.len() > MAX_SETTINGS || self.settings_values.len() > MAX_SETTINGS {
            return Err(GameConfigError::Invalid("too many settings".to_owned()));
        }
        if Access::from_tag(self.default_access.tag()).is_none() {
            return Err(GameConfigError::Invalid(
                "default_access has an invalid value".to_owned(),
            ));
        }

        let mut slot_names = std::collections::BTreeSet::new();
        for slot in &self.slots {
            if slot.slot.is_empty() || !is_safe_text(&slot.slot, MAX_NAME_LEN) {
                return Err(GameConfigError::Invalid(format!(
                    "slot name `{}` is empty or too long",
                    slot.slot
                )));
            }
            if slot.object_name.is_empty() || !is_safe_text(&slot.object_name, MAX_OBJECT_NAME_LEN)
            {
                return Err(GameConfigError::Invalid(format!(
                    "slot `{}` object name `{}` is empty or too long",
                    slot.slot, slot.object_name
                )));
            }
            if !slot_names.insert(slot.slot.as_str()) {
                return Err(GameConfigError::Invalid(format!(
                    "duplicate slot `{}`",
                    slot.slot
                )));
            }
        }

        let mut access_slots = std::collections::BTreeSet::new();
        for rule in &self.access {
            if !access_slots.insert(rule.slot.as_str()) {
                return Err(GameConfigError::Invalid(format!(
                    "duplicate access rule for slot `{}`",
                    rule.slot
                )));
            }
            if !slot_names.contains(rule.slot.as_str()) {
                return Err(GameConfigError::Invalid(format!(
                    "access rule references unknown slot `{}`",
                    rule.slot
                )));
            }
            if Access::from_tag(rule.create.tag()).is_none()
                || Access::from_tag(rule.update.tag()).is_none()
                || Access::from_tag(rule.delete.tag()).is_none()
            {
                return Err(GameConfigError::Invalid(format!(
                    "access rule for slot `{}` has an invalid value",
                    rule.slot
                )));
            }
        }

        let mut schema_by_name = std::collections::BTreeMap::new();
        for setting in &self.settings_schema {
            if setting.name.is_empty() || !is_safe_text(&setting.name, MAX_NAME_LEN) {
                return Err(GameConfigError::Invalid(format!(
                    "setting name `{}` is empty or too long",
                    setting.name
                )));
            }
            if !value_type_valid(setting.field_type) {
                return Err(GameConfigError::Invalid(format!(
                    "setting `{}` has an invalid type {}",
                    setting.name, setting.field_type
                )));
            }
            if setting.max_text == 0 || usize::from(setting.max_text) > MAX_TEXT_LEN {
                return Err(GameConfigError::Invalid(format!(
                    "setting `{}` max_text {} is out of range",
                    setting.name, setting.max_text
                )));
            }
            if setting.field_type == 1 && setting.min_value > setting.max_value {
                return Err(GameConfigError::Invalid(format!(
                    "setting `{}` range {}..{} is inverted",
                    setting.name, setting.min_value, setting.max_value
                )));
            }
            if schema_by_name
                .insert(setting.name.as_str(), setting)
                .is_some()
            {
                return Err(GameConfigError::Invalid(format!(
                    "duplicate setting `{}`",
                    setting.name
                )));
            }
        }

        let mut value_names = std::collections::BTreeSet::new();
        for value in &self.settings_values {
            let Some(declared) = schema_by_name.get(value.name.as_str()).copied() else {
                return Err(GameConfigError::Invalid(format!(
                    "value references unknown setting `{}`",
                    value.name
                )));
            };
            if !value_names.insert(value.name.as_str()) {
                return Err(GameConfigError::Invalid(format!(
                    "duplicate value for setting `{}`",
                    value.name
                )));
            }
            if value.field_type != declared.field_type {
                return Err(GameConfigError::Invalid(format!(
                    "value type {} differs from setting `{}` type {}",
                    value.field_type, value.name, declared.field_type
                )));
            }
            if declared.field_type == 2 && value.int_value != 0 && value.int_value != 1 {
                return Err(GameConfigError::Invalid(format!(
                    "bool value for setting `{}` is {}, expected 0 or 1",
                    value.name, value.int_value
                )));
            }
            // Legacy content modes leave min=max=0 and do not declare range.
            let has_range = declared.min_value != 0 || declared.max_value != 0;
            if declared.field_type == 1
                && has_range
                && (value.int_value < declared.min_value || value.int_value > declared.max_value)
            {
                return Err(GameConfigError::Invalid(format!(
                    "value {} for setting `{}` is outside {}..{}",
                    value.int_value, value.name, declared.min_value, declared.max_value
                )));
            }
            if declared.field_type == 3
                && !is_safe_text(&value.text_value, usize::from(declared.max_text))
            {
                return Err(GameConfigError::Invalid(format!(
                    "text for setting `{}` exceeds {} bytes",
                    value.name, declared.max_text
                )));
            }
        }
        if value_names.len() != schema_by_name.len() {
            let missing = schema_by_name
                .keys()
                .find(|name| !value_names.contains(**name))
                .copied()
                .unwrap_or("");
            return Err(GameConfigError::Invalid(format!(
                "missing value for setting `{missing}`"
            )));
        }
        Ok(())
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut sorted = self.clone();
        sorted.finalize();
        if sorted.validate().is_err() {
            return Vec::new();
        }

        let mut out = Vec::new();
        out.extend_from_slice(&VERSION.to_le_bytes());
        push_string(&mut out, &sorted.mode_name);
        out.extend_from_slice(&sorted.mode_version.to_le_bytes());

        out.extend_from_slice(&(sorted.slots.len() as u16).to_le_bytes());
        for slot in &sorted.slots {
            push_string(&mut out, &slot.slot);
            push_string(&mut out, &slot.object_name);
        }

        out.extend_from_slice(&(sorted.access.len() as u16).to_le_bytes());
        for rule in &sorted.access {
            push_string(&mut out, &rule.slot);
            out.push(rule.create.tag());
            out.push(rule.update.tag());
            out.push(rule.delete.tag());
        }
        out.push(sorted.default_access.tag());

        out.extend_from_slice(&(sorted.settings_schema.len() as u16).to_le_bytes());
        for setting in &sorted.settings_schema {
            push_string(&mut out, &setting.name);
            out.push(setting.field_type);
            out.extend_from_slice(&setting.min_value.to_le_bytes());
            out.extend_from_slice(&setting.max_value.to_le_bytes());
            out.extend_from_slice(&setting.max_text.to_le_bytes());
        }

        out.extend_from_slice(&(sorted.settings_values.len() as u16).to_le_bytes());
        for value in &sorted.settings_values {
            push_string(&mut out, &value.name);
            out.push(value.field_type);
            out.extend_from_slice(&value.int_value.to_le_bytes());
            push_string(&mut out, &value.text_value);
        }

        out.extend_from_slice(&sorted.mod_schema_hash.to_le_bytes());
        out.extend_from_slice(&sorted.behavior_hash.to_le_bytes());
        out
    }

    pub fn from_bytes(data: &[u8]) -> Result<Self, GameConfigError> {
        let mut cursor = Cursor::new(data);
        let version = cursor.u16().ok_or(GameConfigError::TooSmall)?;
        if version != VERSION {
            return Err(GameConfigError::UnsupportedVersion(version));
        }
        let mode_name = cursor
            .string(MAX_NAME_LEN)
            .ok_or_else(|| GameConfigError::Invalid("mode name is truncated".to_owned()))?;
        if mode_name.is_empty() {
            return Err(GameConfigError::Invalid("mode name is empty".to_owned()));
        }
        let mode_version = cursor.u16().ok_or(GameConfigError::TooSmall)?;

        let slot_count = cursor.u16().ok_or(GameConfigError::TooSmall)? as usize;
        if slot_count > MAX_SLOTS {
            return Err(GameConfigError::Invalid(format!(
                "too many slots: {slot_count}"
            )));
        }
        let mut slots = Vec::with_capacity(slot_count);
        for index in 0..slot_count {
            let slot = cursor
                .string(MAX_NAME_LEN)
                .ok_or_else(|| GameConfigError::Invalid(format!("slot {index} is truncated")))?;
            let object_name = cursor.string(MAX_OBJECT_NAME_LEN).ok_or_else(|| {
                GameConfigError::Invalid(format!("slot `{slot}` object name is truncated"))
            })?;
            slots.push(GameConfigSlot { slot, object_name });
        }

        let access_count = cursor.u16().ok_or(GameConfigError::TooSmall)? as usize;
        if access_count > MAX_SLOTS {
            return Err(GameConfigError::Invalid(format!(
                "too many access rules: {access_count}"
            )));
        }
        let mut access = Vec::with_capacity(access_count);
        for index in 0..access_count {
            let slot = cursor.string(MAX_NAME_LEN).ok_or_else(|| {
                GameConfigError::Invalid(format!("access rule {index} is truncated"))
            })?;
            let create_tag = cursor.u8().ok_or_else(|| {
                GameConfigError::Invalid(format!("access rule `{slot}` is truncated"))
            })?;
            let update_tag = cursor.u8().ok_or_else(|| {
                GameConfigError::Invalid(format!("access rule `{slot}` is truncated"))
            })?;
            let delete_tag = cursor.u8().ok_or_else(|| {
                GameConfigError::Invalid(format!("access rule `{slot}` is truncated"))
            })?;
            let create = Access::from_tag(create_tag).ok_or_else(|| {
                GameConfigError::Invalid(format!(
                    "access rule `{slot}` has invalid create value {create_tag}"
                ))
            })?;
            let update = Access::from_tag(update_tag).ok_or_else(|| {
                GameConfigError::Invalid(format!(
                    "access rule `{slot}` has invalid update value {update_tag}"
                ))
            })?;
            let delete = Access::from_tag(delete_tag).ok_or_else(|| {
                GameConfigError::Invalid(format!(
                    "access rule `{slot}` has invalid delete value {delete_tag}"
                ))
            })?;
            access.push(GameConfigAccess {
                slot,
                create,
                update,
                delete,
            });
        }
        let default_tag = cursor
            .u8()
            .ok_or_else(|| GameConfigError::Invalid("default_access is truncated".to_owned()))?;
        let default_access = Access::from_tag(default_tag).ok_or_else(|| {
            GameConfigError::Invalid(format!("default_access has invalid value {default_tag}"))
        })?;

        let schema_count = cursor.u16().ok_or(GameConfigError::TooSmall)? as usize;
        if schema_count > MAX_SETTINGS {
            return Err(GameConfigError::Invalid(format!(
                "too many settings: {schema_count}"
            )));
        }
        let mut settings_schema = Vec::with_capacity(schema_count);
        for index in 0..schema_count {
            let name = cursor.string(MAX_NAME_LEN).ok_or_else(|| {
                GameConfigError::Invalid(format!("setting schema {index} name is truncated"))
            })?;
            let field_type = cursor.u8().ok_or_else(|| {
                GameConfigError::Invalid(format!("setting `{name}` is truncated"))
            })?;
            let min_value = cursor.i64().ok_or_else(|| {
                GameConfigError::Invalid(format!("setting `{name}` min is truncated"))
            })?;
            let max_value = cursor.i64().ok_or_else(|| {
                GameConfigError::Invalid(format!("setting `{name}` max is truncated"))
            })?;
            let max_text = cursor.u16().ok_or_else(|| {
                GameConfigError::Invalid(format!("setting `{name}` max_text is truncated"))
            })?;
            settings_schema.push(GameConfigSettingSchema {
                name,
                field_type,
                min_value,
                max_value,
                max_text,
            });
        }

        let value_count = cursor.u16().ok_or(GameConfigError::TooSmall)? as usize;
        if value_count > MAX_SETTINGS {
            return Err(GameConfigError::Invalid(format!(
                "too many setting values: {value_count}"
            )));
        }
        let mut settings_values = Vec::with_capacity(value_count);
        for index in 0..value_count {
            let name = cursor.string(MAX_NAME_LEN).ok_or_else(|| {
                GameConfigError::Invalid(format!("setting value {index} name is truncated"))
            })?;
            let field_type = cursor.u8().ok_or_else(|| {
                GameConfigError::Invalid(format!("value for `{name}` is truncated"))
            })?;
            let int_value = cursor.i64().ok_or_else(|| {
                GameConfigError::Invalid(format!("value for `{name}` int is truncated"))
            })?;
            let text_value = cursor.string(MAX_TEXT_LEN).ok_or_else(|| {
                GameConfigError::Invalid(format!("value for `{name}` text is truncated"))
            })?;
            settings_values.push(GameConfigSettingValue {
                name,
                field_type,
                int_value,
                text_value,
            });
        }

        let mod_schema_hash = cursor.u64().ok_or(GameConfigError::TooSmall)?;
        let behavior_hash = cursor.u64().ok_or(GameConfigError::TooSmall)?;
        if cursor.remaining() != 0 {
            return Err(GameConfigError::TrailingBytes);
        }

        let mut parsed = Self {
            mode_name,
            mode_version,
            slots,
            access,
            default_access,
            settings_schema,
            settings_values,
            mod_schema_hash,
            behavior_hash,
            rules_hash: 0,
        };
        parsed.finalize();
        parsed.validate()?;
        Ok(parsed)
    }
}

impl GameConfigField {
    pub fn int(name: impl Into<String>, value: i64) -> Self {
        Self {
            name: name.into(),
            value: FieldValue::Int(value),
        }
    }

    pub fn boolean(name: impl Into<String>, value: bool) -> Self {
        Self {
            name: name.into(),
            value: FieldValue::Bool(value),
        }
    }

    pub fn text(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: FieldValue::Text(value.into()),
        }
    }
}

fn compute_rules_hash(config: &GameConfig) -> u64 {
    let mut hash = FNV_OFFSET;
    hash_string(&mut hash, &config.mode_name);
    hash_u16(&mut hash, config.mode_version);
    hash_u16(&mut hash, config.slots.len() as u16);
    for slot in &config.slots {
        hash_string(&mut hash, &slot.slot);
        hash_string(&mut hash, &slot.object_name);
    }
    hash_u16(&mut hash, config.access.len() as u16);
    for rule in &config.access {
        hash_string(&mut hash, &rule.slot);
        hash_u8(&mut hash, rule.create.tag());
        hash_u8(&mut hash, rule.update.tag());
        hash_u8(&mut hash, rule.delete.tag());
    }
    hash_u8(&mut hash, config.default_access.tag());
    hash_u16(&mut hash, config.settings_schema.len() as u16);
    for setting in &config.settings_schema {
        hash_string(&mut hash, &setting.name);
        hash_u8(&mut hash, setting.field_type);
        hash_i64(&mut hash, setting.min_value);
        hash_i64(&mut hash, setting.max_value);
        hash_u16(&mut hash, setting.max_text);
    }
    hash_u16(&mut hash, config.settings_values.len() as u16);
    for value in &config.settings_values {
        hash_string(&mut hash, &value.name);
        hash_u8(&mut hash, value.field_type);
        hash_i64(&mut hash, value.int_value);
        hash_string(&mut hash, &value.text_value);
    }
    hash_u64(&mut hash, config.mod_schema_hash);
    hash_u64(&mut hash, config.behavior_hash);
    hash
}

struct Cursor<'a> {
    data: &'a [u8],
    offset: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, offset: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.offset)
    }

    fn bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.offset.checked_add(len)?;
        if end > self.data.len() {
            return None;
        }
        let slice = &self.data[self.offset..end];
        self.offset = end;
        Some(slice)
    }

    fn u8(&mut self) -> Option<u8> {
        self.bytes(1).map(|b| b[0])
    }

    fn u16(&mut self) -> Option<u16> {
        self.bytes(2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    }

    fn u64(&mut self) -> Option<u64> {
        self.bytes(8)
            .map(|b| u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
    }

    fn i64(&mut self) -> Option<i64> {
        self.u64().map(|value| value as i64)
    }

    fn string(&mut self, max: usize) -> Option<String> {
        let len = self.u16()? as usize;
        if len > max {
            return None;
        }
        let bytes = self.bytes(len)?;
        std::str::from_utf8(bytes).ok().map(ToOwned::to_owned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{Config, Passembloss};

    fn passembloss() -> Config {
        let mut config = Config::new(Type::PASSEMBLOSS);
        config.initial_rnd = 12345;
        config.initial_cash = 500;
        config.artefacts_using = 0;
        config.in_escave_time = 60;
        config.color = 2;
        if let GameMode::Passembloss(mode) = &mut config.game_type {
            mode.checkpoints_number = 9;
            mode.random_escave = 2;
        }
        config
    }

    #[test]
    fn legacy_config_maps_to_typed_settings() {
        let config = GameConfig::from_legacy(&passembloss());
        assert_eq!(config.mode_name, "passembloss");
        assert_eq!(config.mode_version, 1);
        assert_eq!(config.slots, vec![]);
        assert_eq!(config.access, vec![]);
        assert_eq!(config.default_access, Access::Owner);
        assert_eq!(config.settings_schema.len(), 6);
        assert_eq!(config.settings_values.len(), 6);
        assert!(
            config
                .settings_values
                .iter()
                .any(|field| field.name == "checkpoints_number" && field.int_value == 9)
        );
        assert_ne!(config.rules_hash, 0);
    }

    #[test]
    fn roundtrip_preserves_fields_and_hash() {
        let config = GameConfig::from_legacy(&passembloss());
        let parsed = GameConfig::from_bytes(&config.to_bytes()).unwrap();
        assert_eq!(parsed, config);
        assert!(parsed.same_content(&config));
        assert_eq!(
            config.rules_hash,
            config.clone().rules_hash,
            "rules hash is stable"
        );
    }

    #[test]
    fn hash_changes_with_a_parameter() {
        let a = GameConfig::from_legacy(&passembloss());
        let mut legacy = passembloss();
        if let GameMode::Passembloss(mode) = &mut legacy.game_type {
            mode.checkpoints_number = 10;
        }
        let b = GameConfig::from_legacy(&legacy);
        assert_ne!(a.rules_hash, b.rules_hash);
    }

    #[test]
    fn rejects_legacy_version_and_trailing_bytes() {
        let config = GameConfig::from_legacy(&passembloss());
        let mut bytes = config.to_bytes();
        bytes[0..2].copy_from_slice(&1u16.to_le_bytes());
        assert_eq!(
            GameConfig::from_bytes(&bytes),
            Err(GameConfigError::UnsupportedVersion(1))
        );

        let mut bytes = config.to_bytes();
        bytes.push(0);
        assert_eq!(
            GameConfig::from_bytes(&bytes),
            Err(GameConfigError::TrailingBytes)
        );
    }

    #[test]
    fn cxx_golden_hash_matches() {
        let mut config = passembloss();
        config.initial_rnd = 12345;
        config.initial_cash = 500;
        config.artefacts_using = 0;
        config.in_escave_time = 60;
        config.color = 2;
        let mut typed = GameConfig::from_legacy(&config);
        typed.mod_schema_hash = 0x1122_3344_5566_7788;
        typed.behavior_hash = 0x8877_6655_4433_2211;
        typed.finalize();
        assert_eq!(typed.rules_hash, 5_646_197_383_085_127_034);
        let parsed = GameConfig::from_bytes(&typed.to_bytes()).unwrap();
        assert_eq!(parsed.rules_hash, 5_646_197_383_085_127_034);
    }

    #[test]
    fn modern_mod_config_access_matrix_and_golden_hash() {
        let mut config = GameConfig {
            mode_name: "example:control_point".to_owned(),
            mode_version: 3,
            slots: vec![
                GameConfigSlot {
                    slot: "control_point".to_owned(),
                    object_name: "example:control_point_marker".to_owned(),
                },
                GameConfigSlot {
                    slot: "result".to_owned(),
                    object_name: "example:control_point_result".to_owned(),
                },
            ],
            access: vec![
                GameConfigAccess::uniform("control_point", Access::Host),
                GameConfigAccess {
                    slot: "result".to_owned(),
                    create: Access::Host,
                    update: Access::Everyone,
                    delete: Access::Host,
                },
            ],
            default_access: Access::Host,
            settings_schema: vec![
                GameConfigSettingSchema {
                    name: "enabled".to_owned(),
                    field_type: 2,
                    min_value: 0,
                    max_value: 0,
                    max_text: 256,
                },
                GameConfigSettingSchema {
                    name: "hold_ms".to_owned(),
                    field_type: 1,
                    min_value: 1000,
                    max_value: 600000,
                    max_text: 256,
                },
                GameConfigSettingSchema {
                    name: "label".to_owned(),
                    field_type: 3,
                    min_value: 0,
                    max_value: 0,
                    max_text: 32,
                },
            ],
            settings_values: vec![
                GameConfigSettingValue {
                    name: "enabled".to_owned(),
                    field_type: 2,
                    int_value: 1,
                    text_value: String::new(),
                },
                GameConfigSettingValue {
                    name: "hold_ms".to_owned(),
                    field_type: 1,
                    int_value: 45000,
                    text_value: String::new(),
                },
                GameConfigSettingValue {
                    name: "label".to_owned(),
                    field_type: 3,
                    int_value: 0,
                    text_value: "center".to_owned(),
                },
            ],
            mod_schema_hash: 0x1122_3344_5566_7788,
            behavior_hash: 0x8877_6655_4433_2211,
            rules_hash: 0,
        };
        config.finalize();
        assert_eq!(config.rules_hash, 7_551_871_703_231_486_499);
        let bytes = config.to_bytes();
        let parsed = GameConfig::from_bytes(&bytes).unwrap();
        assert!(parsed.same_content(&config));

        assert!(config.allows(
            "example:control_point_marker",
            GameOperation::Create,
            true,
            true
        ));
        assert!(!config.allows(
            "example:object/control_point_marker",
            GameOperation::Create,
            false,
            true
        ));
        assert!(config.allows(
            "example:control_point_result",
            GameOperation::Update,
            false,
            false
        ));
        assert!(!config.allows("turret:turret", GameOperation::Create, false, true));
    }

    #[test]
    fn access_matrix_covers_all_values_and_operations() {
        let config_for = |access: Access, default_access: Access| {
            let mut config = GameConfig {
                mode_name: "example:matrix".to_owned(),
                mode_version: 1,
                slots: if access == Access::Owner {
                    vec![]
                } else {
                    vec![GameConfigSlot {
                        slot: "thing".to_owned(),
                        object_name: "example:thing".to_owned(),
                    }]
                },
                access: if access == Access::Owner {
                    vec![]
                } else {
                    vec![GameConfigAccess::uniform("thing", access)]
                },
                default_access,
                settings_schema: vec![],
                settings_values: vec![],
                mod_schema_hash: 1,
                behavior_hash: 2,
                rules_hash: 0,
            };
            config.finalize();
            config
        };

        for (access, default_access) in [
            (Access::Owner, Access::Everyone),
            (Access::Host, Access::Everyone),
            (Access::Everyone, Access::Owner),
        ] {
            let config = config_for(access, default_access);
            // Side-mod type uses default_access.
            let side_expected = match default_access {
                Access::Owner => (true, false, true),
                Access::Host => (false, true, false),
                Access::Everyone => (true, true, true),
            };
            if access == Access::Owner {
                // Slot-less config uses default_access for every type.
                assert_eq!(
                    config.allows("side:thing", GameOperation::Create, false, false),
                    side_expected.0
                );
                assert_eq!(
                    config.allows("side:thing", GameOperation::Update, false, false),
                    side_expected.1
                );
                assert_eq!(
                    config.allows("side:thing", GameOperation::Update, false, true),
                    side_expected.1
                );
                assert_eq!(
                    config.allows("side:thing", GameOperation::Delete, false, true),
                    side_expected.2
                );
                continue;
            }
            match access {
                Access::Owner => unreachable!(),
                Access::Host => {
                    assert!(config.allows("example:thing", GameOperation::Create, true, false));
                    assert!(!config.allows("example:thing", GameOperation::Create, false, false));
                    assert!(config.allows("example:thing", GameOperation::Update, true, false));
                    assert!(!config.allows("example:thing", GameOperation::Update, false, true));
                    assert!(config.allows("example:thing", GameOperation::Delete, true, false));
                    assert!(!config.allows("example:thing", GameOperation::Delete, false, true));
                }
                Access::Everyone => {
                    assert!(config.allows("example:thing", GameOperation::Create, false, false));
                    assert!(config.allows("example:thing", GameOperation::Update, false, false));
                    assert!(config.allows("example:thing", GameOperation::Delete, false, false));
                }
            }
            // Side mod still uses default_access, not the slot rule.
            assert_eq!(
                config.allows("side:thing", GameOperation::Create, true, false),
                true
            );
        }

        // Owner rule: anyone creates, only owner updates/deletes.
        let owner = config_for(Access::Owner, Access::Owner);
        assert!(owner.allows("example:thing", GameOperation::Create, false, false));
        assert!(owner.allows("example:thing", GameOperation::Update, false, true));
        assert!(!owner.allows("example:thing", GameOperation::Update, false, false));
        assert!(owner.allows("example:thing", GameOperation::Delete, false, true));
        assert!(!owner.allows("example:thing", GameOperation::Delete, false, false));
        // Canonical `mod:leaf` and `mod:object/leaf` forms match.
        assert!(owner.allows("example:object/thing", GameOperation::Create, false, false));
    }

    #[test]
    fn rejects_invalid_configs_with_named_field() {
        let base = GameConfig {
            mode_name: "example:test".to_owned(),
            mode_version: 1,
            slots: vec![GameConfigSlot {
                slot: "a".to_owned(),
                object_name: "example:thing".to_owned(),
            }],
            access: vec![GameConfigAccess::uniform("missing", Access::Host)],
            default_access: Access::Owner,
            settings_schema: vec![GameConfigSettingSchema {
                name: "count".to_owned(),
                field_type: 1,
                min_value: 0,
                max_value: 3,
                max_text: 256,
            }],
            settings_values: vec![GameConfigSettingValue {
                name: "count".to_owned(),
                field_type: 1,
                int_value: 9,
                text_value: String::new(),
            }],
            mod_schema_hash: 1,
            behavior_hash: 2,
            rules_hash: 0,
        };
        let error = base.validate().unwrap_err().to_string();
        assert!(error.contains("missing"), "{error}");

        let mut out_of_range = base.clone();
        out_of_range.access[0].slot = "a".to_owned();
        let error = out_of_range.validate().unwrap_err().to_string();
        assert!(error.contains("count"), "{error}");

        let mut legacy_version = base;
        legacy_version.access[0].slot = "a".to_owned();
        legacy_version.settings_values[0].int_value = 1;
        let bytes = legacy_version.to_bytes();
        let mut tampered = bytes.clone();
        tampered[0] = 3;
        assert_eq!(
            GameConfig::from_bytes(&tampered),
            Err(GameConfigError::UnsupportedVersion(3))
        );
    }
}
