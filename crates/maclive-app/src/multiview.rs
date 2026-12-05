use crate::backend::AppBackend;
use maclive_core::{ProxyPolicy, RoomInfo, StreamSource};
use maclive_player::MpvPlayer;
use std::sync::Arc;

pub struct MultiViewSlot {
    pub room: Option<RoomInfo>,
    pub player: Option<Arc<MpvPlayer>>,
    pub proxy_url: Option<String>,
    pub stream_label: Option<String>,
    pub loading: bool,
    pub error: Option<String>,
}

impl Default for MultiViewSlot {
    fn default() -> Self {
        Self {
            room: None,
            player: None,
            proxy_url: None,
            stream_label: None,
            loading: false,
            error: None,
        }
    }
}

/// Manages a 2x2 Multi-View grid with independent `libmpv` instances and single-slot solo audio.
pub struct MultiViewGrid {
    pub slots: [MultiViewSlot; 4],
    pub solo_audio_slot: usize,
    pub base_volume: u32,
}

impl MultiViewGrid {
    pub fn new(base_volume: u32) -> Self {
        Self {
            slots: [
                MultiViewSlot::default(),
                MultiViewSlot::default(),
                MultiViewSlot::default(),
                MultiViewSlot::default(),
            ],
            solo_audio_slot: 0,
            base_volume,
        }
    }

    pub fn next_free_slot(&self) -> usize {
        for (i, s) in self.slots.iter().enumerate() {
            if s.room.is_none() && !s.loading {
                return i;
            }
        }
        0
    }

    pub fn set_slot_stream(
        &mut self,
        slot_idx: usize,
        backend: &AppBackend,
        room: RoomInfo,
        streams: &[StreamSource],
        proxy_policy: &ProxyPolicy,
    ) {
        if slot_idx >= 4 {
            return;
        }
        let slot = &mut self.slots[slot_idx];
        slot.loading = false;
        slot.error = None;

        let Some(first) = streams.first() else {
            slot.room = Some(room);
            slot.error = Some("当前未开播".into());
            return;
        };

        let Ok(url) = backend.register_proxied_stream(first, proxy_policy) else {
            slot.error = Some("代理注册失败".into());
            return;
        };

        let player = slot
            .player
            .clone()
            .or_else(|| MpvPlayer::new(640, 360).ok().map(Arc::new));
        let Some(player) = player else {
            slot.error = Some("libmpv 初始化失败".into());
            return;
        };

        let vol = if slot_idx == self.solo_audio_slot {
            self.base_volume
        } else {
            0
        };
        let _ = player.set_volume(vol);
        let _ = player.load_url(&url);

        slot.room = Some(room);
        slot.player = Some(player);
        slot.proxy_url = Some(url);
        slot.stream_label = Some(first.label.clone());
    }

    pub fn set_solo_audio(&mut self, slot_idx: usize) {
        if slot_idx >= 4 {
            return;
        }
        self.solo_audio_slot = slot_idx;
        for (i, slot) in self.slots.iter().enumerate() {
            if let Some(p) = &slot.player {
                let _ = p.set_volume(if i == slot_idx { self.base_volume } else { 0 });
            }
        }
    }

    pub fn clear_slot(&mut self, slot_idx: usize) {
        if slot_idx < 4 {
            self.slots[slot_idx] = MultiViewSlot::default();
        }
    }

    pub fn clear_all(&mut self) {
        for i in 0..4 {
            self.slots[i] = MultiViewSlot::default();
        }
    }
}
