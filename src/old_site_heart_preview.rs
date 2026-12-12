//! Authored display cue for the separate geometry-only Old Site preview.
use super::Renderer;
use strawberry_parity::{
    map::Map,
    room_run::{OldSiteCueTicket, RoomRun, SideExit},
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum OldSiteHeartPreview {
    #[default]
    Disabled,
    Standalone,
}
enum Phase {
    AwaitingContact,
    Opened(OldSiteCueTicket),
    Completed,
}
#[derive(Clone, Copy)]
pub(super) enum Cue {
    Open,
    Playing,
    Complete,
    Finished,
}

pub(super) struct Director {
    mode: OldSiteHeartPreview,
    attached: bool,
    phase: Phase,
}

impl Director {
    pub(super) fn from_entry(
        map: &Map<'_>,
        room: &RoomRun,
        campaign: bool,
        story: bool,
        mode: OldSiteHeartPreview,
    ) -> Result<Self, String> {
        let authored = !campaign
            && !story
            && room.has_ordinary_dash()
            && map.name == "2-OldSite"
            && room.name == "lvl_start"
            && RoomRun::spawn_at(map, "lvl_start", 0).ok()
                == Some([
                    room.actor.horizontal.position(),
                    room.actor.vertical.axis.position(),
                ]);
        if mode == OldSiteHeartPreview::Standalone && !authored {
            return Err("invalid standalone Old Site heart cue entry".into());
        }
        Ok(Self {
            mode,
            attached: false,
            phase: Phase::AwaitingContact,
        })
    }

    pub(super) fn retire(&mut self) {
        self.attached = false;
        self.phase = Phase::AwaitingContact;
    }

    pub(super) fn invalidate_live_contact(&mut self, room: &mut RoomRun) {
        if self.attached {
            self.retire();
            room.retire_old_site_heart_cue();
        }
    }

    pub(super) fn follow(
        &mut self,
        old: &RoomRun,
        new: &mut RoomRun,
        exit: SideExit,
        map: &Map<'_>,
    ) -> Result<(), String> {
        self.retire();
        if self.mode != OldSiteHeartPreview::Disabled
            && old.name == "lvl_s1"
            && new.name == "lvl_s2"
            && exit == SideExit::Up
        {
            // Generated from the unique installed room marker only after an
            // actual ordinary upward transition, never from a staged spawn.
            new.enable_old_site_heart_cue(map)
                .map_err(|e| e.to_string())?;
            self.attached = true;
        }
        Ok(())
    }

    pub(super) fn draw(
        &self,
        renderer: &Renderer,
        room: &RoomRun,
        visible: bool,
    ) -> Result<Option<Cue>, String> {
        if !self.attached || !visible {
            return Ok(None);
        }
        let cue = match &self.phase {
            Phase::AwaitingContact if room.old_site_heart_cue_pending() => Some(Cue::Open),
            Phase::Opened(_) if room.old_site_heart_cue_supported() => Some(Cue::Complete),
            Phase::Opened(_) => Some(Cue::Playing),
            Phase::Completed => Some(Cue::Finished),
            _ => None,
        };
        if let Some(cue) = cue {
            let (rgb, w) = match cue {
                Cue::Open => ((218, 183, 74), 10),
                Cue::Playing => ((218, 183, 74), 14),
                Cue::Complete | Cue::Finished => ((101, 223, 180), 18),
            };
            renderer.color(rgb)?;
            renderer.fill(160 - w / 2, 8, w, 3)?;
        }
        Ok(cue)
    }

    pub(super) fn after_present(
        &mut self,
        cue: Option<Cue>,
        room: &mut RoomRun,
    ) -> Result<(), String> {
        if !self.attached {
            return Ok(());
        }
        match (cue, &self.phase) {
            (Some(Cue::Open), Phase::AwaitingContact) => {
                let ticket = room
                    .opened_old_site_heart_cue()
                    .ok_or("missing live Old Site presentation ticket")?;
                self.phase = Phase::Opened(ticket);
            }
            (Some(Cue::Complete), Phase::Opened(ticket)) => {
                // Receipt exists only after the distinct closing drawing has
                // returned from the real SDL Present and same-room validation.
                if !room.finished_old_site_heart_cue(ticket) {
                    return Err("expired Old Site presentation ticket".into());
                }
                self.phase = Phase::Completed;
            }
            (Some(Cue::Playing), Phase::Opened(_))
            | (Some(Cue::Finished), Phase::Completed)
            | (None, _) => (),
            _ => return Err("out-of-order Old Site authored presentation".into()),
        }
        Ok(())
    }
}
