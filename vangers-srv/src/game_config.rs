// Typed, versioned game configuration.
//
// The legacy `ServerData`/`Config` structure remains the protocol-6 adapter.
// This model is the extensible representation: a named mode, a seed, a rules
// hash and bounded typed parameters. The server stores it, compares it and
// serves it; it does not interpret gameplay rules.

use crate::game::{Config, GameMode, Type};

pub const CAPABILITY: &[u8] = b"VANGERS-GAMECONFIG/3";
pub const VERSION: u16 = 1;
pub const MAX_FIELDS: usize = 64;
pub const MAX_NAME_LEN: usize = 64;
pub const MAX_TEXT_LEN: usize = 256;

// Reserved config fields that carry the mode authority policy. Mod field names
// are identifiers without dots, so they cannot collide with these.
pub const AUTHORITY_FIELD: &str = "authority";
pub const AUTHORITY_ROLE_FIELD: &str = "authority.role_field";
pub const AUTHORITY_ROLE_PREFIX: &str = "authority.";

const MAX_AUTHORITY_ROLE_LEN: usize = 32;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameConfigField {
    pub name: String,
    pub value: FieldValue,
}

/// Who may create/update/delete a replicated entity of a declared role. The
/// relay enforces the mode's declared policy without simulating the mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Authority {
    /// The entity owner is authoritative.
    SelfOnly,
    /// Only the client that configured the game may create or modify it.
    Host,
    /// Any client in the game may create or modify it.
    Shared,
}

impl Authority {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "self" => Some(Self::SelfOnly),
            "host" => Some(Self::Host),
            "shared" => Some(Self::Shared),
            _ => None,
        }
    }

    #[allow(dead_code)]
    pub fn name(self) -> &'static str {
        match self {
            Self::SelfOnly => "self",
            Self::Host => "host",
            Self::Shared => "shared",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuthorityRule {
    pub create: Authority,
    pub update: Authority,
    pub delete: Authority,
}

impl AuthorityRule {
    pub fn uniform(authority: Authority) -> Self {
        Self {
            create: authority,
            update: authority,
            delete: authority,
        }
    }
}

/// Declarative authority policy carried by the typed game config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorityPolicy {
    pub role_field: String,
    pub default: Authority,
    rules: std::collections::HashMap<String, AuthorityRule>,
}

impl Default for AuthorityPolicy {
    fn default() -> Self {
        Self {
            role_field: "role".to_owned(),
            default: Authority::SelfOnly,
            rules: std::collections::HashMap::new(),
        }
    }
}

impl AuthorityPolicy {
    pub fn rule(&self, role: &str) -> AuthorityRule {
        self.rules
            .get(role)
            .copied()
            .unwrap_or_else(|| AuthorityRule::uniform(self.default))
    }

    /// Reads the declared role from replicated entity state.
    pub fn role_from_state<'a>(&self, state: &'a [GameConfigField]) -> &'a str {
        state
            .iter()
            .find(|field| field.name == self.role_field)
            .map(|field| field.value.as_text())
            .unwrap_or("")
    }

    pub fn parse(config: &GameConfig) -> Result<Self, GameConfigError> {
        let mut policy = Self::default();
        for field in &config.fields {
            if field.name == AUTHORITY_FIELD {
                let text = authority_text(&field.name, &field.value)?;
                policy.default = Authority::parse(text).ok_or_else(|| {
                    GameConfigError::InvalidAuthority(format!("unknown authority `{text}`"))
                })?;
            } else if field.name == AUTHORITY_ROLE_FIELD {
                let text = authority_text(&field.name, &field.value)?;
                if !is_identifier(text) {
                    return Err(GameConfigError::InvalidAuthority(
                        "role field must be an identifier".to_owned(),
                    ));
                }
                policy.role_field = text.to_owned();
            }
        }
        // Rule fields default to the mode authority, so parse them after the
        // default regardless of wire field order.
        for field in &config.fields {
            let Some(rest) = field.name.strip_prefix(AUTHORITY_ROLE_PREFIX) else {
                continue;
            };
            if field.name == AUTHORITY_ROLE_FIELD {
                continue;
            }
            let Some((role, operation)) = rest.split_once('.') else {
                return Err(GameConfigError::InvalidAuthority(format!(
                    "malformed authority field `{}`",
                    field.name
                )));
            };
            if !is_identifier(role) || role.len() > MAX_AUTHORITY_ROLE_LEN {
                return Err(GameConfigError::InvalidAuthority(format!(
                    "invalid authority role `{role}`"
                )));
            }
            if operation.contains('.') {
                return Err(GameConfigError::InvalidAuthority(format!(
                    "malformed authority field `{}`",
                    field.name
                )));
            }
            let text = authority_text(&field.name, &field.value)?;
            let authority = Authority::parse(text).ok_or_else(|| {
                GameConfigError::InvalidAuthority(format!(
                    "unknown authority `{text}` in `{}`",
                    field.name
                ))
            })?;
            let rule = policy
                .rules
                .entry(role.to_owned())
                .or_insert_with(|| AuthorityRule::uniform(policy.default));
            match operation {
                "create" => rule.create = authority,
                "update" => rule.update = authority,
                "delete" => rule.delete = authority,
                _ => {
                    return Err(GameConfigError::InvalidAuthority(format!(
                        "unknown authority operation `{operation}`"
                    )));
                }
            }
        }
        Ok(policy)
    }
}

fn authority_text<'a>(name: &str, value: &'a FieldValue) -> Result<&'a str, GameConfigError> {
    match value {
        FieldValue::Text(text) => Ok(text),
        _ => Err(GameConfigError::InvalidAuthority(format!(
            "`{name}` must be text"
        ))),
    }
}

fn is_identifier(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_NAME_LEN
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameConfig {
    pub mode_name: String,
    pub mode_version: u16,
    pub rng_seed: u64,
    pub rules_hash: u64,
    pub fields: Vec<GameConfigField>,
}

#[derive(Debug, Clone, PartialEq, Eq, ::thiserror::Error)]
pub enum GameConfigError {
    #[error("game config payload is too small")]
    TooSmall,
    #[error("unsupported game config version {0}")]
    UnsupportedVersion(u16),
    #[error("mode name is too long")]
    ModeNameTooLong,
    #[error("too many fields: {0}")]
    TooManyFields(usize),
    #[error("field {0} is malformed")]
    MalformedField(usize),
    #[error("field {0} name is too long")]
    FieldNameTooLong(usize),
    #[error("field {0} text is too long")]
    FieldTextTooLong(usize),
    #[error("game config has trailing bytes")]
    TrailingBytes,
    #[error("game config rules hash mismatch")]
    HashMismatch,
    #[error("invalid authority policy: {0}")]
    InvalidAuthority(String),
}

impl GameConfig {
    pub fn from_legacy(config: &Config) -> Self {
        let mut fields = vec![
            GameConfigField::int("color", i64::from(config.color)),
            GameConfigField::int("in_escave_time", i64::from(config.in_escave_time)),
            GameConfigField::int("initial_cash", i64::from(config.initial_cash)),
            GameConfigField::int("artefacts_using", i64::from(config.artefacts_using)),
        ];

        let (mode_name, mode_fields) = match &config.game_type {
            GameMode::VanWar(mode) => (
                "van_war",
                vec![
                    GameConfigField::int("nascency", i64::from(mode.nascency)),
                    GameConfigField::int("team_mode", i64::from(mode.team_mode)),
                    GameConfigField::int("world_access", i64::from(mode.world_access)),
                    GameConfigField::int("max_kills", i64::from(mode.max_kills)),
                    GameConfigField::int("max_time", i64::from(mode.max_time)),
                ],
            ),
            GameMode::Mechosoma(mode) => (
                "mechosoma",
                vec![
                    GameConfigField::int("world", i64::from(mode.world)),
                    GameConfigField::int("product_quantity1", i64::from(mode.product_quantity1)),
                    GameConfigField::int("product_quantity2", i64::from(mode.product_quantity2)),
                    GameConfigField::int("one_at_a_time", i64::from(mode.one_at_a_time)),
                    GameConfigField::int("team_mode", i64::from(mode.team_mode)),
                ],
            ),
            GameMode::Passembloss(mode) => (
                "passembloss",
                vec![
                    GameConfigField::int("checkpoints_number", i64::from(mode.checkpoints_number)),
                    GameConfigField::int("random_escave", i64::from(mode.random_escave)),
                ],
            ),
            GameMode::Mustodont(mode) => (
                "mustodont",
                vec![
                    GameConfigField::int("unique_mechos_name", i64::from(mode.unique_mechos_name)),
                    GameConfigField::int("team_mode", i64::from(mode.team_mode)),
                ],
            ),
            GameMode::Huntage => ("huntage", vec![]),
            GameMode::MirRage => ("mir_rage", vec![]),
        };
        fields.extend(mode_fields);

        let mut result = Self {
            mode_name: mode_name.to_owned(),
            mode_version: 1,
            rng_seed: u64::from(config.initial_rnd as u32),
            rules_hash: 0,
            fields,
        };
        result.recompute_hash();
        result
    }

    pub fn recompute_hash(&mut self) {
        self.fields.sort_by(|a, b| a.name.cmp(&b.name));
        self.rules_hash = compute_hash(
            &self.mode_name,
            self.mode_version,
            self.rng_seed,
            &self.fields,
        );
    }

    pub fn same_content(&self, other: &Self) -> bool {
        self.mode_name == other.mode_name
            && self.mode_version == other.mode_version
            && self.rng_seed == other.rng_seed
            && self.rules_hash == other.rules_hash
            && self.fields == other.fields
    }

    /// Parses and validates the declarative authority policy. Legacy typed
    /// configs without authority fields keep the owner-based default.
    pub fn authority_policy(&self) -> Result<AuthorityPolicy, GameConfigError> {
        AuthorityPolicy::parse(self)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut sorted = self.clone();
        sorted.recompute_hash();

        let mut out = Vec::new();
        out.extend_from_slice(&VERSION.to_le_bytes());
        push_string(&mut out, &sorted.mode_name);
        out.extend_from_slice(&sorted.mode_version.to_le_bytes());
        out.extend_from_slice(&sorted.rng_seed.to_le_bytes());
        out.extend_from_slice(&sorted.rules_hash.to_le_bytes());
        out.extend_from_slice(&(sorted.fields.len() as u16).to_le_bytes());
        for field in &sorted.fields {
            push_string(&mut out, &field.name);
            out.push(field.value.type_tag());
            out.extend_from_slice(&field.value.as_i64().to_le_bytes());
            push_string(&mut out, field.value.as_text());
        }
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
            .ok_or(GameConfigError::ModeNameTooLong)?;
        let mode_version = cursor.u16().ok_or(GameConfigError::TooSmall)?;
        let rng_seed = cursor.u64().ok_or(GameConfigError::TooSmall)?;
        let declared_hash = cursor.u64().ok_or(GameConfigError::TooSmall)?;
        let count = cursor.u16().ok_or(GameConfigError::TooSmall)? as usize;
        if count > MAX_FIELDS {
            return Err(GameConfigError::TooManyFields(count));
        }

        let mut fields = Vec::with_capacity(count);
        for index in 0..count {
            let name = cursor
                .string(MAX_NAME_LEN)
                .ok_or(GameConfigError::FieldNameTooLong(index))?;
            let tag = cursor.u8().ok_or(GameConfigError::MalformedField(index))?;
            let int_value = cursor.i64().ok_or(GameConfigError::MalformedField(index))?;
            let text = cursor
                .string(MAX_TEXT_LEN)
                .ok_or(GameConfigError::FieldTextTooLong(index))?;
            let value = match tag {
                1 => FieldValue::Int(int_value),
                2 => FieldValue::Bool(int_value != 0),
                3 => FieldValue::Text(text),
                _ => return Err(GameConfigError::MalformedField(index)),
            };
            fields.push(GameConfigField { name, value });
        }
        if cursor.remaining() != 0 {
            return Err(GameConfigError::TrailingBytes);
        }

        let mut parsed = Self {
            mode_name,
            mode_version,
            rng_seed,
            rules_hash: declared_hash,
            fields,
        };
        parsed.recompute_hash();
        if parsed.rules_hash != declared_hash {
            return Err(GameConfigError::HashMismatch);
        }
        parsed.authority_policy()?;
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

    #[allow(dead_code)]
    pub fn boolean(name: impl Into<String>, value: bool) -> Self {
        Self {
            name: name.into(),
            value: FieldValue::Bool(value),
        }
    }

    #[allow(dead_code)]
    pub fn text(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: FieldValue::Text(value.into()),
        }
    }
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

fn compute_hash(
    mode_name: &str,
    mode_version: u16,
    rng_seed: u64,
    fields: &[GameConfigField],
) -> u64 {
    let mut hash = FNV_OFFSET;
    hash_string(&mut hash, mode_name);
    hash_u16(&mut hash, mode_version);
    hash_u64(&mut hash, rng_seed);
    hash_u16(&mut hash, fields.len() as u16);
    for field in fields {
        hash_string(&mut hash, &field.name);
        hash_u8(&mut hash, field.value.type_tag());
        hash_i64(&mut hash, field.value.as_i64());
        hash_string(&mut hash, field.value.as_text());
    }
    hash
}

fn push_string(out: &mut Vec<u8>, value: &str) {
    out.extend_from_slice(&(value.len() as u16).to_le_bytes());
    out.extend_from_slice(value.as_bytes());
}

fn hash_string(hash: &mut u64, value: &str) {
    hash_u16(hash, value.len() as u16);
    hash_bytes(hash, value.as_bytes());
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
        let result = &self.data[self.offset..end];
        self.offset = end;
        Some(result)
    }

    fn u8(&mut self) -> Option<u8> {
        self.bytes(1).map(|value| value[0])
    }

    fn u16(&mut self) -> Option<u16> {
        self.bytes(2)
            .map(|value| u16::from_le_bytes([value[0], value[1]]))
    }

    fn u64(&mut self) -> Option<u64> {
        self.bytes(8).map(|value| {
            u64::from_le_bytes([
                value[0], value[1], value[2], value[3], value[4], value[5], value[6], value[7],
            ])
        })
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
        if let GameMode::Passembloss(mode) = &mut config.game_type {
            mode.checkpoints_number = 9;
            mode.random_escave = 2;
        }
        config
    }

    #[test]
    fn legacy_config_maps_to_typed_fields() {
        let config = GameConfig::from_legacy(&passembloss());
        assert_eq!(config.mode_name, "passembloss");
        assert_eq!(config.rng_seed, 12345);
        assert!(
            config
                .fields
                .iter()
                .any(|field| field.name == "checkpoints_number")
        );
        assert!(
            config
                .fields
                .iter()
                .any(|field| field.name == "random_escave")
        );
        assert_ne!(config.rules_hash, 0);
    }

    #[test]
    fn roundtrip_preserves_fields_and_hash() {
        let config = GameConfig::from_legacy(&passembloss());
        let parsed = GameConfig::from_bytes(&config.to_bytes()).unwrap();
        assert_eq!(parsed, config);
        assert!(parsed.same_content(&config));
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
    fn rejects_tampered_hash_and_trailing_bytes() {
        let config = GameConfig::from_legacy(&passembloss());
        let mut bytes = config.to_bytes();
        let hash_offset = 2 + 2 + config.mode_name.len() + 2 + 8;
        bytes[hash_offset] ^= 0x80;
        assert_eq!(
            GameConfig::from_bytes(&bytes),
            Err(GameConfigError::HashMismatch)
        );

        let mut bytes = config.to_bytes();
        bytes.push(0);
        assert_eq!(
            GameConfig::from_bytes(&bytes),
            Err(GameConfigError::TrailingBytes)
        );
    }

    #[test]
    fn mode_name_mapping_is_stable() {
        let config = passembloss();
        assert_eq!(mode_name_for(&config), "passembloss");
    }

    #[test]
    fn cxx_golden_hash_matches() {
        let config = Config {
            initial_rnd: 12345,
            initial_cash: 500,
            artefacts_using: 0,
            in_escave_time: 60,
            color: 2,
            game_type: GameMode::Passembloss(Passembloss {
                checkpoints_number: 9,
                random_escave: 2,
            }),
        };
        let typed = GameConfig::from_legacy(&config);
        assert_eq!(typed.rules_hash, 3_897_653_039_371_294_987);
    }

    fn text_field(name: &str, value: &str) -> GameConfigField {
        GameConfigField {
            name: name.to_owned(),
            value: FieldValue::Text(value.to_owned()),
        }
    }

    fn int_field(name: &str, value: i64) -> GameConfigField {
        GameConfigField {
            name: name.to_owned(),
            value: FieldValue::Int(value),
        }
    }

    fn authority_config(fields: Vec<GameConfigField>) -> GameConfig {
        let mut config = GameConfig {
            mode_name: "example:snake".to_owned(),
            mode_version: 1,
            rng_seed: 7,
            rules_hash: 0,
            fields,
        };
        config.recompute_hash();
        config
    }

    #[test]
    fn parses_declarative_authority_policy() {
        let config = authority_config(vec![
            text_field("authority", "self"),
            text_field("authority.role_field", "kind"),
            text_field("authority.checkpoint.create", "host"),
            text_field("authority.checkpoint.update", "host"),
            text_field("authority.progress.create", "self"),
            text_field("authority.progress.update", "shared"),
        ]);
        let policy = config.authority_policy().unwrap();
        assert_eq!(policy.role_field, "kind");
        assert_eq!(policy.default, Authority::SelfOnly);
        let checkpoint = policy.rule("checkpoint");
        assert_eq!(checkpoint.create, Authority::Host);
        assert_eq!(checkpoint.update, Authority::Host);
        assert_eq!(checkpoint.delete, Authority::SelfOnly);
        let progress = policy.rule("progress");
        assert_eq!(progress.create, Authority::SelfOnly);
        assert_eq!(progress.update, Authority::Shared);
        assert_eq!(policy.rule("unknown").create, Authority::SelfOnly);

        let state = vec![text_field("kind", "progress"), int_field("expected", 1)];
        assert_eq!(policy.role_from_state(&state), "progress");
        assert_eq!(policy.role_from_state(&[]), "");
    }

    #[test]
    fn rejects_invalid_authority_policy() {
        let invalid = [
            vec![text_field("authority", "everyone")],
            vec![text_field("authority.checkpoint.execute", "host")],
            vec![text_field("authority.role_field", "bad name")],
            vec![int_field("authority", 1)],
        ];
        for fields in invalid {
            let config = authority_config(fields);
            assert!(matches!(
                config.authority_policy(),
                Err(GameConfigError::InvalidAuthority(_))
            ));
            assert!(matches!(
                GameConfig::from_bytes(&config.to_bytes()),
                Err(GameConfigError::InvalidAuthority(_))
            ));
        }
    }

    #[test]
    fn legacy_typed_config_keeps_self_authority() {
        let config = GameConfig::from_legacy(&passembloss());
        let policy = config.authority_policy().unwrap();
        assert_eq!(policy.role_field, "role");
        assert_eq!(policy.default, Authority::SelfOnly);
        assert_eq!(policy.rule("anything").update, Authority::SelfOnly);
    }
}
