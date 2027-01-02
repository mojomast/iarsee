//! One-shot, local Pixel Board to Sprite Viewer handoff.
//!
//! Grants are trusted host decisions, not self-authenticating credentials.
use crate::{Id, Package, RoomApp, Scope, BOARD_SIDE, PALETTE_SIZE};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub const SPRITE_BYTES: usize = BOARD_SIDE * BOARD_SIDE;
/// Maximum transfer IDs retained by one broker; no automatic eviction.
pub const MAX_TRANSFERS: usize = 1024;

/// Sprite Viewer is a distinct built-in consumer, not a `RoomApp` package.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewerScope {
    pub room: Id,
    pub instance: Id,
}

/// Host-assigned transfer identity and provenance. Participant IDs are scoped
/// separately to their respective applications.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Provenance {
    pub transfer: Id,
    pub source: Scope,
    pub destination: ViewerScope,
    pub producer: Id,
    pub consumer: Id,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Export,
    Import,
}

/// Explicit, host-owned authorization for exactly one transfer and direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransferGrant {
    pub provenance: Provenance,
    pub direction: Direction,
    pub generation: u64,
    pub active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferError {
    Scope,
    Unauthorized,
    StaleGrant,
    Integrity,
    Duplicate,
    Capacity,
}

/// Retains consumed transfer IDs for its lifetime; do not create multiple
/// brokers for the same host authorization domain.
#[derive(Default)]
pub struct SpriteBroker {
    issued: BTreeSet<Id>,
}

/// Opaque and non-cloneable: no bytes or import/export entry points are exposed.
pub struct PendingSprite {
    provenance: Provenance,
    export_generation: u64,
    import_generation: u64,
    pixels: [u8; SPRITE_BYTES],
    digest: [u8; 32],
}

/// A viewer can display one snapshot but cannot export it via this API.
pub struct SpriteViewer {
    scope: ViewerScope,
    current: Option<DisplayedSprite>,
}

struct DisplayedSprite {
    provenance: Provenance,
    pixels: [u8; SPRITE_BYTES],
}

fn check_grants(
    provenance: Provenance,
    export: &TransferGrant,
    import: &TransferGrant,
) -> Result<(), TransferError> {
    if provenance.source.package != Package::PixelBoard
        || provenance.source.room != provenance.destination.room
        || provenance.source.instance == provenance.destination.instance
    {
        return Err(TransferError::Scope);
    }
    if export.provenance != provenance
        || import.provenance != provenance
        || export.direction != Direction::Export
        || import.direction != Direction::Import
        || !export.active
        || !import.active
    {
        return Err(TransferError::Unauthorized);
    }
    Ok(())
}

impl SpriteBroker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Snapshot a local board after explicit authorization by both parties.
    /// A successful preparation permanently spends its ID in this broker.
    pub fn prepare(
        &mut self,
        board: &RoomApp,
        provenance: Provenance,
        export: &TransferGrant,
        import: &TransferGrant,
    ) -> Result<PendingSprite, TransferError> {
        if board.scope() != provenance.source {
            return Err(TransferError::Scope);
        }
        check_grants(provenance, export, import)?;
        if self.issued.contains(&provenance.transfer) {
            return Err(TransferError::Duplicate);
        }
        if self.issued.len() >= MAX_TRANSFERS {
            return Err(TransferError::Capacity);
        }
        let mut pixels = [0; SPRITE_BYTES];
        for y in 0..BOARD_SIDE {
            for x in 0..BOARD_SIDE {
                pixels[y * BOARD_SIDE + x] =
                    board.pixel(x as u8, y as u8).ok_or(TransferError::Scope)?;
            }
        }
        let digest = checksum(&provenance, export.generation, import.generation, &pixels);
        self.issued.insert(provenance.transfer);
        Ok(PendingSprite {
            provenance,
            export_generation: export.generation,
            import_generation: import.generation,
            pixels,
            digest,
        })
    }
}

impl SpriteViewer {
    pub fn new(scope: ViewerScope) -> Self {
        Self {
            scope,
            current: None,
        }
    }

    pub fn scope(&self) -> ViewerScope {
        self.scope
    }

    /// Consumes the pending object even on failure. The host must synchronize
    /// grant lookup, revocation, and this call to avoid a check/use race.
    pub fn deliver(
        &mut self,
        pending: PendingSprite,
        export: &TransferGrant,
        import: &TransferGrant,
    ) -> Result<(), TransferError> {
        if self.scope != pending.provenance.destination {
            return Err(TransferError::Scope);
        }
        check_grants(pending.provenance, export, import)?;
        if export.generation != pending.export_generation
            || import.generation != pending.import_generation
        {
            return Err(TransferError::StaleGrant);
        }
        if pending.pixels.iter().any(|&pixel| pixel >= PALETTE_SIZE)
            || checksum(
                &pending.provenance,
                pending.export_generation,
                pending.import_generation,
                &pending.pixels,
            ) != pending.digest
        {
            return Err(TransferError::Integrity);
        }
        self.current = Some(DisplayedSprite {
            provenance: pending.provenance,
            pixels: pending.pixels,
        });
        Ok(())
    }

    pub fn provenance(&self) -> Option<Provenance> {
        self.current.as_ref().map(|sprite| sprite.provenance)
    }

    pub fn pixel(&self, x: u8, y: u8) -> Option<u8> {
        if x as usize >= BOARD_SIDE || y as usize >= BOARD_SIDE {
            return None;
        }
        self.current
            .as_ref()
            .map(|sprite| sprite.pixels[y as usize * BOARD_SIDE + x as usize])
    }
}

fn checksum(
    provenance: &Provenance,
    export_gen: u64,
    import_gen: u64,
    pixels: &[u8; SPRITE_BYTES],
) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"iarsee.local.pixel-to-sprite.v1\0");
    hash.update(provenance.transfer);
    hash.update(provenance.source.room);
    hash.update(provenance.source.instance);
    // The type fixes the source package to PixelBoard and destination to SpriteViewer.
    hash.update(provenance.destination.room);
    hash.update(provenance.destination.instance);
    hash.update(provenance.producer);
    hash.update(provenance.consumer);
    hash.update(export_gen.to_be_bytes());
    hash.update(import_gen.to_be_bytes());
    hash.update(pixels);
    hash.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Action, Capability, Event, Grant, Stamp, VERSION};

    fn fixture() -> (RoomApp, Provenance, TransferGrant, TransferGrant) {
        let source = Scope {
            room: [1; 32],
            instance: [2; 32],
            package: Package::PixelBoard,
        };
        let destination = ViewerScope {
            room: source.room,
            instance: [3; 32],
        };
        let provenance = Provenance {
            transfer: [4; 32],
            source,
            destination,
            producer: [5; 32],
            consumer: [6; 32],
        };
        let export = TransferGrant {
            provenance,
            direction: Direction::Export,
            generation: 1,
            active: true,
        };
        let import = TransferGrant {
            provenance,
            direction: Direction::Import,
            generation: 2,
            active: true,
        };
        let mut board = RoomApp::new(source);
        let actor = provenance.producer;
        board
            .apply(
                &Event {
                    version: VERSION,
                    scope: source,
                    generation: 1,
                    stamp: Stamp { counter: 1, actor },
                    action: Action::Pixel {
                        x: 15,
                        y: 15,
                        color: 9,
                    },
                },
                actor,
                &Grant {
                    scope: source,
                    actor,
                    capability: Capability::Write,
                    generation: 1,
                    active: true,
                },
            )
            .unwrap();
        (board, provenance, export, import)
    }

    #[test]
    fn snapshot_is_one_shot_and_keeps_provenance() {
        let (board, p, export, import) = fixture();
        let mut broker = SpriteBroker::new();
        let pending = broker.prepare(&board, p, &export, &import).unwrap();
        assert!(matches!(
            broker.prepare(&board, p, &export, &import),
            Err(TransferError::Duplicate)
        ));
        let mut viewer = SpriteViewer::new(p.destination);
        viewer.deliver(pending, &export, &import).unwrap();
        assert_eq!(viewer.provenance(), Some(p));
        assert_eq!(viewer.pixel(15, 15), Some(9));
        assert_eq!(viewer.pixel(0, 0), Some(0));
        assert_eq!(viewer.pixel(16, 0), None);
    }

    #[test]
    fn revoked_or_regranted_either_side_cannot_deliver() {
        let (board, p, export, import) = fixture();
        for side in 0..2 {
            for regrant in [false, true] {
                let pending = SpriteBroker::new()
                    .prepare(&board, p, &export, &import)
                    .unwrap();
                let (mut a, mut b) = (export, import);
                let g = if side == 0 { &mut a } else { &mut b };
                if regrant {
                    g.generation += 1;
                } else {
                    g.active = false;
                }
                let mut viewer = SpriteViewer::new(p.destination);
                assert_eq!(
                    viewer.deliver(pending, &a, &b),
                    Err(if regrant {
                        TransferError::StaleGrant
                    } else {
                        TransferError::Unauthorized
                    })
                );
                assert_eq!(viewer.provenance(), None);
            }
        }
    }

    #[test]
    fn scope_binding_and_grant_mismatch() {
        let (board, p, export, import) = fixture();
        let mut broker = SpriteBroker::new();
        let mut wrong = p;
        wrong.destination.room = [9; 32];
        assert!(matches!(
            broker.prepare(&board, wrong, &export, &import),
            Err(TransferError::Scope)
        ));
        wrong = p;
        wrong.destination.instance = p.source.instance;
        assert!(matches!(
            broker.prepare(&board, wrong, &export, &import),
            Err(TransferError::Scope)
        ));
        let mut bad = import;
        bad.provenance.consumer = [7; 32];
        assert!(matches!(
            broker.prepare(&board, p, &export, &bad),
            Err(TransferError::Unauthorized)
        ));
        let pending = broker.prepare(&board, p, &export, &import).unwrap();
        let mut viewer = SpriteViewer::new(ViewerScope {
            room: p.destination.room,
            instance: [9; 32],
        });
        assert_eq!(
            viewer.deliver(pending, &export, &import),
            Err(TransferError::Scope)
        );
    }

    #[test]
    fn integrity_detects_tampering() {
        let (board, p, export, import) = fixture();
        for mode in 0..3 {
            let mut pending = SpriteBroker::new()
                .prepare(&board, p, &export, &import)
                .unwrap();
            match mode {
                0 => pending.pixels[0] = 1,
                1 => pending.pixels[0] = 16,
                _ => pending.digest[0] ^= 1,
            }
            assert_eq!(
                SpriteViewer::new(p.destination).deliver(pending, &export, &import),
                Err(TransferError::Integrity)
            );
        }
        let mut pending = SpriteBroker::new()
            .prepare(&board, p, &export, &import)
            .unwrap();
        pending.provenance.consumer = [8; 32];
        let mut a = export;
        let mut b = import;
        a.provenance = pending.provenance;
        b.provenance = pending.provenance;
        assert_eq!(
            SpriteViewer::new(p.destination).deliver(pending, &a, &b),
            Err(TransferError::Integrity)
        );
    }

    #[test]
    fn snapshot_survives_board_changes_and_failed_delivery_preserves_view() {
        let (mut board, p, export, import) = fixture();
        let mut broker = SpriteBroker::new();
        let pending = broker.prepare(&board, p, &export, &import).unwrap();
        let actor = p.producer;
        board
            .apply(
                &Event {
                    version: VERSION,
                    scope: p.source,
                    generation: 1,
                    stamp: Stamp { counter: 2, actor },
                    action: Action::Pixel {
                        x: 15,
                        y: 15,
                        color: 3,
                    },
                },
                actor,
                &Grant {
                    scope: p.source,
                    actor,
                    capability: Capability::Write,
                    generation: 1,
                    active: true,
                },
            )
            .unwrap();
        let mut viewer = SpriteViewer::new(p.destination);
        viewer.deliver(pending, &export, &import).unwrap();
        assert_eq!(viewer.pixel(15, 15), Some(9));
        let mut next = p;
        next.transfer = [10; 32];
        let mut next_export = export;
        let mut next_import = import;
        next_export.provenance = next;
        next_import.provenance = next;
        let pending = broker
            .prepare(&board, next, &next_export, &next_import)
            .unwrap();
        next_import.active = false;
        assert_eq!(
            viewer.deliver(pending, &next_export, &next_import),
            Err(TransferError::Unauthorized)
        );
        assert_eq!(viewer.pixel(15, 15), Some(9));
        assert_eq!(viewer.provenance(), Some(p));
    }

    #[test]
    fn bounded_broker_fails_closed() {
        let (board, p, export, import) = fixture();
        let mut broker = SpriteBroker::new();
        for n in 0..MAX_TRANSFERS {
            let mut id = [0; 32];
            id[..8].copy_from_slice(&(n as u64).to_be_bytes());
            broker.issued.insert(id);
        }
        assert!(matches!(
            broker.prepare(&board, p, &export, &import),
            Err(TransferError::Capacity)
        ));
    }
}
