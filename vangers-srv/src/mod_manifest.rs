// Mod-set manifest exchanged before attach.
//
// The server deliberately does not load mod content. It stores the manifest
// declared by the client, freezes it into the game on creation and compares
// every later client against it. The manifest is a canonical, self-describing
// list; the aggregate hash is recomputed here so a malformed or inconsistent
// declaration is rejected before it can reach a game.

use crate::protocol::{Action, Packet};

pub const CAPABILITY: &[u8] = b"VANGERS-MODS/1";

pub const MANIFEST_VERSION: u16 = 1;
pub const MAX_MODS: usize = 64;
pub const MAX_NAME_LEN: usize = 96;
pub const MAX_VERSION_LEN: usize = 32;

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModEntry {
    pub name: String,
    pub version: String,
    pub content_hash: u64,
    pub flags: u8,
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
    #[error("manifest entry {0} name is too long")]
    NameTooLong(usize),
    #[error("manifest entry {0} version is too long")]
    VersionTooLong(usize),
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
        content_hash: u64,
        flags: u8,
    ) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
            content_hash,
            flags,
        }
    }
}

impl ModManifest {
    pub fn new(game_id: u32, mut entries: Vec<ModEntry>) -> Self {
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
            let name_len = cursor
                .u16()
                .ok_or(ModManifestError::TruncatedEntry(index))?
                as usize;
            if name_len > MAX_NAME_LEN {
                return Err(ModManifestError::NameTooLong(index));
            }
            let name = cursor
                .bytes(name_len)
                .ok_or(ModManifestError::TruncatedEntry(index))?;
            let version_len = cursor
                .u16()
                .ok_or(ModManifestError::TruncatedEntry(index))?
                as usize;
            if version_len > MAX_VERSION_LEN {
                return Err(ModManifestError::VersionTooLong(index));
            }
            let version = cursor
                .bytes(version_len)
                .ok_or(ModManifestError::TruncatedEntry(index))?;
            let content_hash = cursor
                .u64()
                .ok_or(ModManifestError::TruncatedEntry(index))?;
            let flags = cursor.u8().ok_or(ModManifestError::TruncatedEntry(index))?;

            let name = std::str::from_utf8(name)
                .map_err(|_| ModManifestError::InvalidText(index))?
                .to_owned();
            let version = std::str::from_utf8(version)
                .map_err(|_| ModManifestError::InvalidText(index))?
                .to_owned();
            entries.push(ModEntry {
                name,
                version,
                content_hash,
                flags,
            });
        }

        if cursor.remaining() != 0 {
            return Err(ModManifestError::TrailingBytes(cursor.remaining()));
        }

        entries.sort_by(|a, b| a.name.cmp(&b.name).then(a.version.cmp(&b.version)));
        let computed = compute_hash(&entries);
        if computed != declared_hash {
            return Err(ModManifestError::HashMismatch {
                declared: declared_hash,
                computed,
            });
        }

        Ok(Self {
            game_id,
            hash: declared_hash,
            entries,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&MANIFEST_VERSION.to_le_bytes());
        out.extend_from_slice(&self.game_id.to_le_bytes());
        out.extend_from_slice(&(self.entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&self.hash.to_le_bytes());
        for entry in &self.entries {
            out.extend_from_slice(&(entry.name.len() as u16).to_le_bytes());
            out.extend_from_slice(entry.name.as_bytes());
            out.extend_from_slice(&(entry.version.len() as u16).to_le_bytes());
            out.extend_from_slice(entry.version.as_bytes());
            out.extend_from_slice(&entry.content_hash.to_le_bytes());
            out.push(entry.flags);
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
        let mut data = Vec::with_capacity(15);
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
        hash_u16(&mut hash, entry.name.len() as u16);
        hash_bytes(&mut hash, entry.name.as_bytes());
        hash_u16(&mut hash, entry.version.len() as u16);
        hash_bytes(&mut hash, entry.version.as_bytes());
        hash_u64(&mut hash, entry.content_hash);
        hash_u8(&mut hash, entry.flags);
    }
    hash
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
                ModEntry::new("example:snake", "1.0.0", 0x1111, 1),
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
    }

    #[test]
    fn hash_is_order_independent() {
        let a = ModManifest::new(
            1,
            vec![ModEntry::new("b", "1", 2, 0), ModEntry::new("a", "1", 1, 0)],
        );
        let b = ModManifest::new(
            1,
            vec![ModEntry::new("a", "1", 1, 0), ModEntry::new("b", "1", 2, 0)],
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
    fn rejects_truncated_and_trailing_payloads() {
        let bytes = sample().to_bytes();
        let mut truncated = bytes.clone();
        truncated.pop();
        assert!(matches!(
            ModManifest::from_bytes(&truncated),
            Err(ModManifestError::TruncatedEntry(_))
        ));
        let mut trailing = bytes;
        trailing.push(0);
        assert!(matches!(
            ModManifest::from_bytes(&trailing),
            Err(ModManifestError::TrailingBytes(1))
        ));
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
