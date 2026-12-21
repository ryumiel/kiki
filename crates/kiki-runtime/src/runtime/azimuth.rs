//! Serialized Jester wheel transitions. Each write uses the queue's context fence.
use std::time::{Duration, Instant};

use kiki_api::world_model::{WorldModel, SOURCE_VAICOM_STATE};
use kiki_core::f14_display::{AzimuthSample, WcsMode, Wheel};
use kiki_dcs::vaicom::{
    protocol::{DeviceAction, VaicomCommand},
    VaicomClient,
};
use tokio::sync::RwLock;

#[derive(Debug, PartialEq)]
struct Preset {
    option: u32,
    center: i32,
    width: u8,
}

fn preset(target: i32, width: u8, mode: WcsMode) -> Option<Preset> {
    let default = if mode == WcsMode::Rws { 40 } else { 20 };
    if target == 0 && width != default {
        return Some(Preset {
            option: 1,
            center: 0,
            width: default,
        });
    }
    if target.abs() + i32::from(mode.scan_half_width(width)?) <= 65 {
        return None;
    }
    let (option, center, width) = match target.abs() {
        0..=25 => (2, 20, default),
        26..=45 => (3, 40, 20),
        _ => (4, 55, 10),
    };
    Some(Preset {
        option: if target < 0 { 10 - option } else { option },
        center: center * target.signum(),
        width,
    })
}

struct Operation<'a> {
    world: &'a RwLock<WorldModel>,
    client: &'a VaicomClient,
    mode: WcsMode,
    registration: String,
}

impl Operation<'_> {
    async fn read(&self) -> Result<(AzimuthSample, Instant), &'static str> {
        let world = self.world.read().await;
        if world.f14_display_status().wcs.mode != Some(self.mode)
            || world
                .sources
                .get(SOURCE_VAICOM_STATE)
                .is_none_or(|s| !s.connected || s.stale || s.realtime_stale())
        {
            return Err("registration, WCS or VAICOM state changed");
        }
        let (sample, at, id) = world.f14_azimuth().ok_or("missing or stale pilot sample")?;
        if id != self.registration {
            return Err("Export registration changed");
        }
        Ok((sample, at))
    }

    async fn step(
        &self,
        before: AzimuthSample,
        command: u32,
        value: f64,
        after: AzimuthSample,
    ) -> Result<(), &'static str> {
        if !matches_sample(self.read().await?.0, before) {
            return Err("precondition changed");
        }
        self.client
            .send_command(VaicomCommand::DeviceControl {
                device: None,
                command: None,
                value: None,
                extsequence: vec![DeviceAction {
                    device: 62,
                    command,
                    value,
                }],
                devsequence: vec![],
                client: "KIKI".into(),
            })
            .await
            .map_err(|_| "dispatch failed")?;
        let sent = Instant::now();
        // While moving between detents, argument 80 has no discrete width.
        // Indicator 28 also carries Jester's reply until the subtitle clears.
        // After a selection, observe only: never send on a transient sample.
        let selection = before.wheel == Wheel::Azimuth && after.wheel == Wheel::Closed;
        let timeout = Duration::from_secs(if selection { 6 } else { 3 });
        while sent.elapsed() < timeout {
            tokio::time::sleep(Duration::from_millis(40)).await;
            if selection {
                let model = self.world.read().await;
                if model.f14_display_status().wcs.mode != Some(self.mode)
                    || model
                        .observations
                        .registration(kiki_api::world_model::SOURCE_DCS_LUA)
                        != Some(self.registration.as_str())
                    || !model.context.player_available()
                {
                    return Err("context changed while settling");
                }
                if model.f14_azimuth().is_none() && sent.elapsed() < Duration::from_millis(500) {
                    continue;
                }
            }
            let (sample, at) = self.read().await?;
            if at <= sent {
                continue;
            }
            if matches_sample(sample, after) {
                return Ok(());
            }
            if selection && sample.wheel == Wheel::Other {
                continue;
            }
            if sample.wheel != before.wheel && sample.wheel != after.wheel {
                return Err("unexpected wheel");
            }
            if after.wheel != Wheel::Closed && !matches_sample(sample, before) {
                return Err("scan changed during navigation");
            }
        }
        Err("requested state unconfirmed")
    }
}

fn matches_sample(sample: AzimuthSample, expected: AzimuthSample) -> bool {
    sample.wheel == expected.wheel
        && sample.half_width == expected.half_width
        && (sample.center - expected.center).abs() < 0.001
}

pub(super) async fn execute(
    world: &RwLock<WorldModel>,
    client: &VaicomClient,
    value: f64,
) -> Result<(), &'static str> {
    let target = (value * 65.0).round() as i32;
    if !(-55..=55).contains(&target) || value != f64::from(target) / 65.0 {
        return Err("invalid angle");
    }
    let (op, mut current) = {
        let model = world.read().await;
        let mode = model
            .f14_display_status()
            .wcs
            .mode
            .filter(|m| matches!(m, WcsMode::Rws | WcsMode::TwsMan))
            .ok_or("unsupported mode")?;
        let (sample, _, id) = model.f14_azimuth().ok_or("no pilot observation")?;
        if !mode.permits_azimuth(target.into()) || mode.scan_half_width(sample.half_width).is_none()
        {
            return Err("unverified sector for current mode");
        }
        if sample.wheel != Wheel::Closed {
            return Err("wheel already in use");
        }
        (
            Operation {
                world,
                client,
                mode,
                registration: id.to_owned(),
            },
            sample,
        )
    };
    if let Some(p) = preset(target, current.half_width, op.mode) {
        let root = AzimuthSample {
            wheel: Wheel::Contextual,
            ..current
        };
        let menu = AzimuthSample {
            wheel: Wheel::Azimuth,
            ..current
        };
        op.step(current, 3550, -1.0, root).await?;
        op.step(root, 3554, 1.0, menu).await?;
        current = AzimuthSample {
            wheel: Wheel::Closed,
            center: f64::from(p.center) / 65.0,
            half_width: p.width,
        };
        op.step(menu, 3550 + p.option, 1.0, current).await?;
        log::info!(
            "Confirmed Jester preset: center {}°, half-width {}°",
            p.center,
            p.width
        );
        if p.center == target {
            return Ok(());
        }
    }
    let effective = op
        .mode
        .scan_half_width(current.half_width)
        .ok_or("unknown scan width")?;
    if target.abs() + i32::from(effective) > 65 {
        return Err("insufficient scan clearance");
    }
    op.step(
        current,
        3855,
        value,
        AzimuthSample {
            center: value,
            ..current
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_preserves_feasible_width_and_never_exceeds_scan_limits() {
        for mode in [WcsMode::Rws, WcsMode::TwsMan] {
            for width in [10, 20, 40, 65] {
                for target in -55..=55 {
                    if !mode.permits_azimuth(target.into()) || mode.scan_half_width(width).is_none()
                    {
                        continue;
                    }
                    if let Some(p) = preset(target, width, mode) {
                        assert!(target == 0 || target.abs() + i32::from(width) > 65);
                        assert!(p.center.abs().max(target.abs()) + i32::from(p.width) <= 65);
                        assert_eq!(
                            p.center,
                            [0, 0, 20, 40, 55, 0, -55, -40, -20][p.option as usize]
                        );
                        assert_ne!(p.option, 5);
                    } else {
                        assert!(target.abs() + i32::from(width) <= 65);
                    }
                }
            }
        }
        assert_eq!(
            preset(50, 40, WcsMode::Rws),
            Some(Preset {
                option: 4,
                center: 55,
                width: 10
            })
        );
        assert_eq!(preset(0, 10, WcsMode::TwsMan).unwrap().width, 20);
        assert_eq!(WcsMode::TwsMan.scan_half_width(10), Some(20));
        assert_eq!(WcsMode::TwsMan.scan_half_width(65), None);
        for sign in [-1, 1] {
            assert!(WcsMode::TwsMan.permits_azimuth(sign * 45));
            assert!(!WcsMode::TwsMan.permits_azimuth(sign * 46));
        }
    }
}
