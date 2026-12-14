// Mod-set manifest exchanged before attach (VANGERS-MODS/2).
//
// The server deliberately does not load mod content. It stores the manifest
// declared by the client, freezes it into the game on creation and compares
// every later client against it. The manifest is a canonical, self-describing
// list; the aggregate manifest_hash is recomputed here so a malformed or
// inconsistent declaration is rejected before it can reach a game.

use crate::protocol::{Action, Packet};

pub const CAPABILITY: &[u8] = b"VANGERS-MODS/2";

pub const MANIFEST_VERSION: u16 = 2;
pub const MAX_MODS: usize = 64;
pub const MAX_NAME_LEN: usize = 96;
pub const MAX_VERSION_LEN: usize = 32;
pub const MAX_REQUIRES: usize = 64;
pub const MAX_DEPENDENCIES: usize = 64;
pub const MAX_DEPENDENCY_OP_LEN: usize = 8;
pub const MAX_DEPENDENCY_VERSION_LEN: usize = 32;

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModDependency {
    pub name: String,
    /// Empty when the dependency accepts any version.
    pub op: String,
    pub version: String,
}

impl ModDependency {
    pub fn new(name: impl Into<String>, op: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            op: op.into(),
            version: version.into(),
        }
    }

    /// Canonical text form hashed into the aggregate manifest hash.
    pub fn normalized(&self) -> String {
        if self.op.is_empty() {
            self.name.clone()
        } else {
            format!("{} {} {}", self.name, self.op, self.version)
        }
    }

    fn valid(&self) -> bool {
        !self.name.is_empty()
            && self.name.len() <= MAX_NAME_LEN
            && self.op.len() <= MAX_DEPENDENCY_OP_LEN
            && self.version.len() <= MAX_DEPENDENCY_VERSION_LEN
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModEntry {
    pub name: String,
    pub version: String,
    pub package_hash: u64,
    pub flags: u8,
    pub requires: Vec<String>,
    pub dependencies: Vec<ModDependency>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModManifest {
    pub game_id: u32,
    pub hash: u64,
    pub entries: Vec<ModEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, ::thiserror::Error)]
pub enum ModManifestError {
    #[error("manifest payload is too small")]
    TooSmall,
    #[error("unsupported manifest version {0}")]
    UnsupportedVersion(u16),
    #[error("manifest has {0} mods, maximum is {MAX_MODS}")]
    TooManyMods(usize),
    #[error("manifest entry {0} is truncated")]
    TruncatedEntry(usize),
    #[error("manifest entry {index} (`{name}`) name is too long")]
    NameTooLong { index: usize, name: String },
    #[error("manifest entry {index} (`{name}`) version is too long")]
    VersionTooLong { index: usize, name: String },
    #[error("manifest entry {index} (`{name}`) requires list is malformed")]
    MalformedRequires { index: usize, name: String },
    #[error("manifest entry {index} (`{name}`) dependency list is malformed")]
    MalformedDependency { index: usize, name: String },
    #[error("manifest entry {0} is not valid UTF-8")]
    InvalidText(usize),
    #[error("manifest aggregate hash is {declared:016x}, expected {computed:016x}")]
    HashMismatch { declared: u64, computed: u64 },
    #[error("manifest has {0} trailing bytes")]
    TrailingBytes(usize),
}

impl ModEntry {
    pub fn new(
        name: impl Into<String>,
        version: impl Into<String>,
        package_hash: u64,
        flags: u8,
    ) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
            package_hash,
            flags,
            requires: Vec::new(),
            dependencies: Vec::new(),
        }
    }

    pub fn with_requires(mut self, requires: Vec<String>) -> Self {
        self.requires = requires;
        self
    }

    pub fn with_dependencies(mut self, dependencies: Vec<ModDependency>) -> Self {
        self.dependencies = dependencies;
        self
    }

    fn normalize(&mut self) {
        self.requires.sort();
        self.dependencies.sort_by(|a, b| {
            a.name
                .cmp(&b.name)
                .then(a.op.cmp(&b.op))
                .then(a.version.cmp(&b.version))
        });
    }

    fn valid(&self) -> bool {
        self.name.len() <= MAX_NAME_LEN
            && self.version.len() <= MAX_VERSION_LEN
            && self.requires.len() <= MAX_REQUIRES
            && self.dependencies.len() <= MAX_DEPENDENCIES
            && self
                .requires
                .iter()
                .all(|capability| capability.len() <= MAX_NAME_LEN)
            && self.dependencies.iter().all(ModDependency::valid)
    }
}

impl ModManifest {
    pub fn new(game_id: u32, mut entries: Vec<ModEntry>) -> Self {
        for entry in &mut entries {
            entry.normalize();
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name).then(a.version.cmp(&b.version)));
        let hash = compute_hash(&entries);
        Self {
            game_id,
            hash,
            entries,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Compares the content of two manifests, ignoring the requested game id.
    pub fn same_content(&self, other: &Self) -> bool {
        self.hash == other.hash && self.entries == other.entries
    }

    /// Human-readable description of the first content difference, naming the
    /// affected mod instead of returning a generic mismatch.
    pub fn mismatch_detail(&self, other: &Self) -> Option<String> {
        if self.same_content(other) {
            return None;
        }
        if self.hash != other.hash {
            // Continue with entry-level diagnostics so the message can name
            // the mod. Fall back to the aggregate hash when entries look equal.
            if self.entries == other.entries {
                return Some(format!(
                    "manifest_hash expected {:016x}, got {:016x}",
                    self.hash, other.hash
                ));
            }
        }
        let mut left = self.entries.iter().peekable();
        let mut right = other.entries.iter().peekable();
        while left.peek().is_some() || right.peek().is_some() {
            match (left.peek(), right.peek()) {
                (Some(a), Some(b)) if a.name == b.name && a.version == b.version => {
                    if a != b {
                        let field = if a.package_hash != b.package_hash {
                            format!(
                                "package_hash expected {:016x}, got {:016x}",
                                a.package_hash, b.package_hash
                            )
                        } else if a.flags != b.flags {
                            format!("flags expected {}, got {}", a.flags, b.flags)
                        } else if a.requires != b.requires {
                            "requires differs".to_owned()
                        } else {
                            "dependencies differs".to_owned()
                        };
                        return Some(format!("mod `{}` {}: {field}", a.name, a.version));
                    }
                    left.next();
                    right.next();
                }
                (Some(a), Some(b)) if a.name == b.name => {
                    return Some(format!(
                        "mod `{}` version expected {}, got {}",
                        a.name, a.version, b.version
                    ));
                }
                (Some(a), Some(b)) => {
                    if a.name < b.name {
                        return Some(format!(
                            "mod `{}` {} is missing on the server",
                            a.name, a.version
                        ));
                    }
                    return Some(format!(
                        "mod `{}` {} is missing on the client",
                        b.name, b.version
                    ));
                }
                (Some(a), None) => {
                    return Some(format!(
                        "mod `{}` {} is missing on the server",
                        a.name, a.version
                    ));
                }
                (None, Some(b)) => {
                    return Some(format!(
                        "mod `{}` {} is missing on the client",
                        b.name, b.version
                    ));
                }
                (None, None) => break,
            }
        }
        Some(format!(
            "manifest_hash expected {:016x}, got {:016x}",
            self.hash, other.hash
        ))
    }

    /// Parses a MOD_MANIFEST packet and validates its size, text and hash.
    pub fn from_packet(packet: &Packet) -> Result<Self, ModManifestError> {
        Self::from_bytes(&packet.data)
    }

    pub fn from_bytes(data: &[u8]) -> Result<Self, ModManifestError> {
        let mut cursor = Cursor::new(data);
        let version = cursor.u16().ok_or(ModManifestError::TooSmall)?;
        if version != MANIFEST_VERSION {
            return Err(ModManifestError::UnsupportedVersion(version));
        }
        let game_id = cursor.u32().ok_or(ModManifestError::TooSmall)?;
        let count = cursor.u16().ok_or(ModManifestError::TooSmall)? as usize;
        if count > MAX_MODS {
            return Err(ModManifestError::TooManyMods(count));
        }
        let declared_hash = cursor.u64().ok_or(ModManifestError::TooSmall)?;

        let mut entries = Vec::with_capacity(count);
        for index in 0..count {
            let name = read_string(&mut cursor, MAX_NAME_LEN)
                .ok_or(ModManifestError::TruncatedEntry(index))?;
            if name.len() > MAX_NAME_LEN {
                return Err(ModManifestError::NameTooLong {
                    index,
                    name: name.chars().take(24).collect(),
                });
            }
            let version = read_string(&mut cursor, MAX_VERSION_LEN)
                .ok_or(ModManifestError::TruncatedEntry(index))?;
            if version.len() > MAX_VERSION_LEN {
                return Err(ModManifestError::VersionTooLong { index, name });
            }
            let package_hash = cursor
                .u64()
                .ok_or(ModManifestError::TruncatedEntry(index))?;
            let flags = cursor.u8().ok_or(ModManifestError::TruncatedEntry(index))?;

            let requires_count = cursor.u16().ok_or(ModManifestError::MalformedRequires {
                index,
                name: name.clone(),
            })? as usize;
            if requires_count > MAX_REQUIRES {
                return Err(ModManifestError::MalformedRequires { index, name });
            }
            let mut requires = Vec::with_capacity(requires_count);
            for _ in 0..requires_count {
                let capability = read_string(&mut cursor, MAX_NAME_LEN).ok_or_else(|| {
                    ModManifestError::MalformedRequires {
                        index,
                        name: name.clone(),
                    }
                })?;
                requires.push(capability);
            }

            let dependency_count =
                cursor
                    .u16()
                    .ok_or_else(|| ModManifestError::MalformedDependency {
                        index,
                        name: name.clone(),
                    })? as usize;
            if dependency_count > MAX_DEPENDENCIES {
                return Err(ModManifestError::MalformedDependency { index, name });
            }
            let mut dependencies = Vec::with_capacity(dependency_count);
            for _ in 0..dependency_count {
                let dep_name = read_string(&mut cursor, MAX_NAME_LEN).ok_or_else(|| {
                    ModManifestError::MalformedDependency {
                        index,
                        name: name.clone(),
                    }
                })?;
                let op = read_string(&mut cursor, MAX_DEPENDENCY_OP_LEN).ok_or_else(|| {
                    ModManifestError::MalformedDependency {
                        index,
                        name: name.clone(),
                    }
                })?;
                let dep_version =
                    read_string(&mut cursor, MAX_DEPENDENCY_VERSION_LEN).ok_or_else(|| {
                        ModManifestError::MalformedDependency {
                            index,
                            name: name.clone(),
                        }
                    })?;
                let dependency = ModDependency {
                    name: dep_name,
                    op,
                    version: dep_version,
                };
                if !dependency.valid() {
                    return Err(ModManifestError::MalformedDependency {
                        index,
                        name: name.clone(),
                    });
                }
                dependencies.push(dependency);
            }
            entries.push(ModEntry {
                name,
                version,
                package_hash,
                flags,
                requires,
                dependencies,
            });
        }

        if cursor.remaining() != 0 {
            return Err(ModManifestError::TrailingBytes(cursor.remaining()));
        }

        let manifest = Self::new(game_id, entries);
        if manifest.hash != declared_hash {
            return Err(ModManifestError::HashMismatch {
                declared: declared_hash,
                computed: manifest.hash,
            });
        }
        Ok(manifest)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let manifest = Self::new(self.game_id, self.entries.clone());
        let mut out = Vec::new();
        out.extend_from_slice(&MANIFEST_VERSION.to_le_bytes());
        out.extend_from_slice(&manifest.game_id.to_le_bytes());
        out.extend_from_slice(&(manifest.entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&manifest.hash.to_le_bytes());
        for entry in &manifest.entries {
            push_string(&mut out, &entry.name);
            push_string(&mut out, &entry.version);
            out.extend_from_slice(&entry.package_hash.to_le_bytes());
            out.push(entry.flags);
            out.extend_from_slice(&(entry.requires.len() as u16).to_le_bytes());
            for capability in &entry.requires {
                push_string(&mut out, capability);
            }
            out.extend_from_slice(&(entry.dependencies.len() as u16).to_le_bytes());
            for dependency in &entry.dependencies {
                push_string(&mut out, &dependency.name);
                push_string(&mut out, &dependency.op);
                push_string(&mut out, &dependency.version);
            }
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModManifestStatus {
    Accepted = 1,
    Rejected = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModManifestRejectReason {
    None = 0,
    UnknownGame = 1,
    Mismatch = 2,
    InGame = 3,
    Malformed = 4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModManifestAck {
    pub status: ModManifestStatus,
    pub game_id: u32,
    pub expected_hash: u64,
    pub reason: ModManifestRejectReason,
}

impl ModManifestAck {
    pub fn accepted(game_id: u32, expected_hash: u64) -> Self {
        Self {
            status: ModManifestStatus::Accepted,
            game_id,
            expected_hash,
            reason: ModManifestRejectReason::None,
        }
    }

    pub fn rejected(game_id: u32, expected_hash: u64, reason: ModManifestRejectReason) -> Self {
        Self {
            status: ModManifestStatus::Rejected,
            game_id,
            expected_hash,
            reason,
        }
    }

    pub fn to_packet(self) -> Packet {
        let mut data = Vec::with_capacity(14);
        data.push(self.status as u8);
        data.extend_from_slice(&self.game_id.to_le_bytes());
        data.extend_from_slice(&self.expected_hash.to_le_bytes());
        data.push(self.reason as u8);
        Packet::new(Action::MOD_MANIFEST_ACK, &data)
    }
}

fn compute_hash(entries: &[ModEntry]) -> u64 {
    let mut hash = FNV_OFFSET;
    for entry in entries {
        hash_string(&mut hash, &entry.name);
        hash_string(&mut hash, &entry.version);
        hash_u64(&mut hash, entry.package_hash);
        hash_u8(&mut hash, entry.flags);
        hash_u16(&mut hash, entry.requires.len() as u16);
        for capability in &entry.requires {
            hash_string(&mut hash, capability);
        }
        hash_u16(&mut hash, entry.dependencies.len() as u16);
        for dependency in &entry.dependencies {
            hash_string(&mut hash, &dependency.normalized());
        }
    }
    hash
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

fn hash_string(hash: &mut u64, value: &str) {
    hash_u16(hash, value.len() as u16);
    hash_bytes(hash, value.as_bytes());
}

fn read_string(cursor: &mut Cursor<'_>, max: usize) -> Option<String> {
    let len = cursor.u16()? as usize;
    if len > max {
        return None;
    }
    let bytes = cursor.bytes(len)?;
    std::str::from_utf8(bytes).ok().map(ToOwned::to_owned)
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

    fn u32(&mut self) -> Option<u32> {
        self.bytes(4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> Option<u64> {
        self.bytes(8)
            .map(|b| u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> ModManifest {
        ModManifest::new(
            42,
            vec![
                ModEntry::new("example:snake", "1.0.0", 0x1111, 1)
                    .with_requires(vec!["VANGERS-MODS/2".to_owned()])
                    .with_dependencies(vec![ModDependency::new("base", ">=", "6")]),
                ModEntry::new("base", "6", 0x2222, 0),
            ],
        )
    }

    #[test]
    fn roundtrip_preserves_manifest_and_hash() {
        let manifest = sample();
        let parsed = ModManifest::from_bytes(&manifest.to_bytes()).unwrap();
        assert_eq!(parsed, manifest);
        assert!(parsed.same_content(&manifest));
        assert_eq!(parsed.entries[0].name, "base");
        assert_eq!(parsed.entries[1].name, "example:snake");
        assert_eq!(parsed.entries[1].requires, vec!["VANGERS-MODS/2"]);
        assert_eq!(parsed.entries[1].dependencies[0].normalized(), "base >= 6");
    }

    #[test]
    fn hash_is_order_independent() {
        let a = ModManifest::new(
            1,
            vec![
                ModEntry::new("b", "1", 2, 0),
                ModEntry::new("a", "1", 1, 0)
                    .with_requires(vec!["z".to_owned(), "a".to_owned()])
                    .with_dependencies(vec![
                        ModDependency::new("z", "=", "1"),
                        ModDependency::new("a", ">=", "2"),
                    ]),
            ],
        );
        let b = ModManifest::new(
            1,
            vec![
                ModEntry::new("a", "1", 1, 0)
                    .with_requires(vec!["a".to_owned(), "z".to_owned()])
                    .with_dependencies(vec![
                        ModDependency::new("a", ">=", "2"),
                        ModDependency::new("z", "=", "1"),
                    ]),
                ModEntry::new("b", "1", 2, 0),
            ],
        );
        assert_eq!(a.hash, b.hash);
        assert_eq!(a.entries, b.entries);
    }

    #[test]
    fn rejects_hash_mismatch() {
        let mut bytes = sample().to_bytes();
        bytes[8] ^= 0x80; // declared aggregate hash
        let error = ModManifest::from_bytes(&bytes).unwrap_err();
        assert!(matches!(error, ModManifestError::HashMismatch { .. }));
    }

    #[test]
    fn rejects_v1_payload() {
        let bytes = sample().to_bytes();
        let mut legacy = bytes.clone();
        legacy[0..2].copy_from_slice(&1u16.to_le_bytes());
        assert_eq!(
            ModManifest::from_bytes(&legacy),
            Err(ModManifestError::UnsupportedVersion(1))
        );
    }

    #[test]
    fn rejects_truncated_and_trailing_payloads() {
        let bytes = sample().to_bytes();
        let mut truncated = bytes.clone();
        truncated.pop();
        assert!(matches!(
            ModManifest::from_bytes(&truncated),
            Err(ModManifestError::TruncatedEntry(_))
                | Err(ModManifestError::MalformedRequires { .. })
                | Err(ModManifestError::MalformedDependency { .. })
        ));
        let mut trailing = bytes;
        trailing.push(0);
        assert!(matches!(
            ModManifest::from_bytes(&trailing),
            Err(ModManifestError::TrailingBytes(1))
        ));
    }

    #[test]
    fn mismatch_detail_names_the_mod_and_field() {
        let server = ModManifest::new(1, vec![ModEntry::new("example:snake", "1.0.0", 0x1111, 0)]);
        let client = ModManifest::new(1, vec![ModEntry::new("example:snake", "1.0.0", 0x2222, 0)]);
        let detail = server.mismatch_detail(&client).unwrap();
        assert!(detail.contains("example:snake"), "{detail}");
        assert!(detail.contains("package_hash"), "{detail}");
    }

    #[test]
    fn cross_language_manifest_hash_and_bytes_match_cpp() {
        let manifest = ModManifest::new(
            42,
            vec![
                ModEntry::new("example:snake", "1.0.0", 0x1111, 1)
                    .with_requires(vec!["world.read".to_owned(), "content".to_owned()])
                    .with_dependencies(vec![ModDependency::new("shared", ">=", "1.2.0")]),
                ModEntry::new("base", "6", 0x2222, 0),
            ],
        );
        assert_eq!(manifest.hash, 12_967_245_219_320_559_300);
        assert_eq!(
            manifest.to_bytes(),
            from_hex(
                "02002a0000000200c4f6fbd4d2e8f4b304006261736501003622220000000000000000000000\
                 0d006578616d706c653a736e616b650500312e302e3011110000000000000102000700636f\
                 6e74656e740a00776f726c642e726561640100060073686172656402003e3d0500312e322e30"
            )
        );
        let parsed = ModManifest::from_bytes(&manifest.to_bytes()).unwrap();
        assert_eq!(parsed, manifest);
    }

    fn from_hex(hex: &str) -> Vec<u8> {
        hex.as_bytes()
            .chunks_exact(2)
            .map(|pair| {
                u8::from_str_radix(std::str::from_utf8(pair).expect("ascii"), 16)
                    .expect("valid hex")
            })
            .collect()
    }

    #[test]
    fn ack_layout_is_stable() {
        let ack = ModManifestAck::rejected(7, 0x1234, ModManifestRejectReason::Mismatch);
        let packet = ack.to_packet();
        assert_eq!(packet.action, Action::MOD_MANIFEST_ACK);
        assert_eq!(packet.data.len(), 14);
        assert_eq!(packet.data[0], ModManifestStatus::Rejected as u8);
        assert_eq!(&packet.data[1..5], &7u32.to_le_bytes());
        assert_eq!(&packet.data[5..13], &0x1234u64.to_le_bytes());
        assert_eq!(packet.data[13], ModManifestRejectReason::Mismatch as u8);
    }
}
