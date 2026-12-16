use super::{BTreeSet, Publisher};
use kiki_api::world_model::{DcsSamples, LuaSamples};
use serde_json::{json, Value};

pub(super) const RADIO: &str = "radio.recipients";

pub(super) fn definitions() -> Vec<Value> {
    let mut fields = Vec::new();
    for (name, kind, description, source) in [
        ("aircraft", "string", "Aircraft type", "DCS Export"),
        ("seat", "number", "Observed seat index", "LoGetPlayerSeat"),
        ("power", "boolean", "Estimated power", "DCS-BIOS estimate"),
        ("wow", "boolean", "Weight on wheels", "DCS-BIOS"),
    ] {
        fields.push(json!({"name":name,"kind":kind,"unit":"unitless","description":description,"source":source,"targeted":false}));
    }
    fields.push(json!({"name":"radio","children":[{"name":"recipients","kind":"roster","unit":"unitless","description":"Radio recipients","source":"VAICOM panel","targeted":true}]}));
    fields
}

impl Publisher {
    pub(super) fn capture_dcs(&mut self, dcs: &DcsSamples, lua: Option<LuaSamples>) {
        let seat = lua.map(|s| s.seat).unwrap_or_default();
        let source = lua.map_or_else(
            || "export:unavailable".into(),
            |s| format!("export:{}", s.source_generation),
        );
        self.observe(
            ("aircraft".into(), None),
            Some((json!(dcs.aircraft), seat.observed_at_ms, source.clone())),
        );
        self.observe(
            ("seat".into(), None),
            Some((
                json!(seat.value),
                seat.observed_at_ms,
                format!("{source}:{}", seat.continuity),
            )),
        );
        for (name, field, source) in [
            ("power", dcs.power, "bios:estimate"),
            ("wow", dcs.wow, "bios"),
        ] {
            self.observe(
                (name.into(), None),
                Some((
                    json!(field.value),
                    field.observed_at_ms,
                    format!("{source}:{}", field.continuity),
                )),
            );
        }
        let mut previous: BTreeSet<_> = self
            .current
            .keys()
            .filter(|k| k.0 == RADIO)
            .cloned()
            .collect();
        let Some(panel) = &dcs.radios else {
            for key in previous {
                self.observe(key, Some((Value::Null, 0, "panel:unavailable".into())));
            }
            return;
        };
        // Reserve the envelope and all other rows before accepting whole lists.
        let mut remaining = 65535usize - 512;
        for (key, s) in self.current.iter().filter(|(k, _)| k.0 != RADIO) {
            remaining = remaining.saturating_sub(
                serde_json::to_vec(&(&key.0, &key.1, &s.value, s.at, &s.proof, false))
                    .unwrap()
                    .len()
                    + 1,
            );
        }
        let proof = format!("panel:{}", panel.generation);
        let overhead = panel.channels.len() * 160;
        if remaining < overhead || self.current.len() - previous.len() + panel.channels.len() > 1024
        {
            if !previous.is_empty() {
                self.snapshot = true;
            }
            self.current.retain(|k, _| k.0 != RADIO);
            return;
        }
        remaining -= overhead;
        let old = std::mem::take(&mut self.radio_incarnations);
        for channel in &panel.channels {
            let id = channel.id;
            let list = &channel.pairs;
            self.radio_incarnations.insert(id, channel.incarnation);
            let key = (RADIO.into(), Some(id.to_string()));
            if previous.remove(&key) && old.get(&id).is_some_and(|v| *v != channel.incarnation) {
                self.observe(key.clone(), None);
            }
            let whole = list.as_ref().filter(|rows| {
                let bytes = serde_json::to_vec(rows).unwrap().len();
                if bytes > remaining {
                    return false;
                }
                remaining -= bytes;
                true
            });
            self.observe(
                key,
                Some((
                    json!(whole),
                    panel.at_ms,
                    format!("{proof}:{}:{}", channel.incarnation, channel.continuity),
                )),
            );
        }
        for key in previous {
            self.observe(key, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::PublicationRef;
    use super::*;
    use kiki_api::world_model::RadioSamples;
    use std::time::{Duration, Instant};

    #[test]
    fn world_model_coalesced_channel_loss_and_reappearance() {
        use kiki_api::world_model::{CommsRadio, VaicomSnapshot, WorldModel};
        let mut m = WorldModel::default();
        m.context.active("run", Some("player"));
        m.producer_context_enabled = true;
        let mut snapshot = VaicomSnapshot {
            radios_observed: true,
            roster_observed: true,
            radios: vec![CommsRadio {
                name: "one".into(),
                frequency_mhz: 251.,
                modulation: None,
                volume: None,
                guard: None,
                intercom: None,
                device_id: None,
            }],
            ..Default::default()
        };
        let r = PublicationRef {
            provider: "p".into(),
            publication: "a".into(),
        };
        let mut p = Publisher::new("r".into(), Some(10.)).unwrap();
        let mut now = Instant::now();
        let mut publish = |m: &WorldModel| {
            p.capture_dcs(&m.dcs_samples(), None);
            let frame = p
                .flush(&r, now)
                .unwrap()
                .expect("a same-value recovery needs a new row");
            p.submitted(&frame, now);
            now += Duration::from_millis(110);
            frame
        };
        m.update_from_panel(&snapshot, Some(0), Instant::now());
        publish(&m);
        m.update_from_panel(&snapshot, None, Instant::now());
        m.update_from_panel(&snapshot, Some(0), Instant::now());
        let recovered = publish(&m);
        assert_eq!(recovered["rows"][0][5], true);
        assert_eq!(recovered["deleted"], json!([]));
        let channel = snapshot.radios.pop().unwrap();
        m.update_from_panel(&snapshot, Some(0), Instant::now());
        snapshot.radios.push(channel);
        m.update_from_panel(&snapshot, Some(0), Instant::now());
        let replaced = publish(&m);
        assert_eq!(replaced["deleted"], json!([[RADIO, "1"]]));
        assert_eq!(replaced["rows"][0][2], json!([]));

        // A complete count cannot certify an invalid label between reads.
        snapshot.radios.push(CommsRadio {
            frequency_mhz: 252.,
            ..snapshot.radios[0].clone()
        });
        let mut receive = |m: &mut WorldModel, len| {
            snapshot
                .recipients
                .entry("tower".into())
                .or_default()
                .insert(
                    1,
                    kiki_api::world_model::CommsRecipient {
                        id: 1,
                        callsign: "A".repeat(len),
                        freq: Some(251.),
                        ..Default::default()
                    },
                );
            m.update_from_panel(&snapshot, Some(1), Instant::now());
        };
        receive(&mut m, 128);
        let valid = publish(&m);
        let expected = json!([["A".repeat(128), "tower"]]);
        assert_eq!(valid["rows"][0][2], expected);
        receive(&mut m, 129);
        receive(&mut m, 128);
        let restored = publish(&m);
        assert_eq!(restored["rows"].as_array().unwrap().len(), 1);
        assert_eq!(restored["rows"][0][1], "1");
        assert_eq!(restored["rows"][0][2], expected);
        assert_eq!(restored["rows"][0][5], true);
        assert_eq!(restored["deleted"], json!([]));
    }

    #[test]
    fn world_model_unreadable_recipient_frequency_breaks_only_uncertain_channels() {
        use kiki_api::world_model::WorldModel;
        let mut m = WorldModel::default();
        m.context.active("run", Some("player"));
        m.producer_context_enabled = true;
        let mut p = Publisher::new("r".into(), Some(10.)).unwrap();
        let r = PublicationRef {
            provider: "p".into(),
            publication: "a".into(),
        };
        let mut now = Instant::now();
        let mut publish = |m: &WorldModel| {
            p.capture_dcs(&m.dcs_samples(), None);
            let frame = p.flush(&r, now).unwrap().expect("expected radio change");
            p.submitted(&frame, now);
            now += Duration::from_millis(110);
            frame
        };
        let receive = |m: &mut WorldModel, freq: &str| {
            let state: kiki_dcs::vaicom::state::VaicomState = serde_json::from_value(json!({
                "chunk2":{"playerunitid":17,"radios":[{"name":"one","freq":251.0},{"name":"two","freq":252.0}]},
                "chunk4":{"availablerecipients":{}},
                "chunk5":{"availablerecipients":{"ATC":[
                    {"id_":17,"callsign":"Self","freq":"0","altfreq":[]},
                    {"id_":42,"callsign":"A","freq":freq,"altfreq":[252000000]}]}},
                "chunk6":{"availablerecipients":{}}, "chunk7":{"availablerecipients":{}},
                "chunk8":{"availablerecipients":{},"roster_count":2}
            })).unwrap();
            let snapshot = kiki_dcs::vaicom::vaicom_state_to_snapshot(&state);
            m.update_from_panel(&snapshot, state.roster_count(), Instant::now());
        };
        receive(&mut m, "251000000");
        let initial = publish(&m);
        let roster = json!([["A", "ATC"]]);
        for id in ["1", "2"] {
            assert!(initial["rows"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row[0] == RADIO && row[1] == id && row[2] == roster));
        }
        let check = |frame: Value, value: Value, broken: bool| {
            let rows = frame["rows"].as_array().unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0][0], RADIO);
            assert_eq!(rows[0][1], "1");
            assert_eq!(rows[0][2], value);
            assert_eq!(rows[0][5], broken);
            assert_eq!(frame["deleted"], json!([]));
        };
        receive(&mut m, "0");
        check(publish(&m), Value::Null, true);
        receive(&mut m, "251000000");
        check(publish(&m), roster.clone(), true);
        receive(&mut m, "0");
        receive(&mut m, "251000000");
        check(publish(&m), roster, true);
        receive(&mut m, "253000000");
        check(publish(&m), json!([]), false);
    }

    #[test]
    fn world_model_resync_orders_radio_removal_before_reappearance() {
        let mut p = Publisher::new("r".into(), Some(10.)).unwrap();
        let r = PublicationRef {
            provider: "p".into(),
            publication: "a".into(),
        };
        let now = Instant::now();
        let channel = |id, incarnation| kiki_api::world_model::ChannelRoster {
            id,
            incarnation,
            pairs: Some(vec![]),
            ..Default::default()
        };
        let capture = |p: &mut Publisher, incarnation| {
            let samples = DcsSamples {
                radios: Some(RadioSamples {
                    generation: 1,
                    at_ms: incarnation,
                    channels: vec![channel(1, incarnation), channel(2, 1)],
                }),
                ..Default::default()
            };
            p.capture_dcs(&samples, None);
        };
        capture(&mut p, 1);
        p.flush(&r, now).unwrap().unwrap();
        capture(&mut p, 2);
        p.resync(
            &r,
            &json!({"provider_id":"p","publication_id":"a","definition_revision":"r"}),
        );
        let recovery = p.flush(&r, now).unwrap().unwrap();
        assert_eq!(recovery["type"], "world_snapshot");
        let radios: Vec<_> = recovery["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row[0] == RADIO)
            .map(|row| &row[1])
            .collect();
        assert_eq!(radios, vec![&json!("2")]);
        let delta = p.flush(&r, now).unwrap().unwrap();
        assert_eq!(delta["deleted"], json!([[RADIO, "1"]]));
        assert_eq!(delta["rows"].as_array().unwrap().len(), 1);
        assert_eq!(delta["rows"][0][1], "1");
        assert_eq!(delta["rows"][0][2], json!([]));
        assert_eq!(delta["rows"][0][5], true);
    }

    #[test]
    fn full_rosters_or_invalidation_and_independent_boolean_recovery() {
        let mut p = Publisher::new("r".into(), Some(10.)).unwrap();
        let r = PublicationRef {
            provider: "p".into(),
            publication: "a".into(),
        };
        let mut now = Instant::now();
        let mut tick = |samples: &DcsSamples| {
            p.capture_dcs(samples, None);
            let frame = p.flush(&r, now).unwrap().unwrap();
            assert!(serde_json::to_vec(&frame).unwrap().len() < 65536);
            p.submitted(&frame, now);
            now += Duration::from_millis(110);
            frame
        };
        let mut s = DcsSamples::default();
        s.power.value = Some(false);
        s.wow.value = Some(false);
        s.radios = Some(RadioSamples {
            generation: 1,
            at_ms: 1,
            channels: vec![kiki_api::world_model::ChannelRoster {
                id: 1,
                pairs: Some(vec![]),
                ..Default::default()
            }],
        });
        let first = tick(&s);
        assert!(first["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row[0] == RADIO && row[2] == json!([])));
        s.power.value = None;
        s.wow.value = None;
        s.radios.as_mut().unwrap().channels[0].pairs =
            Some(vec![("X".repeat(128), "Y".repeat(128)); 256]);
        let lost = tick(&s);
        assert_eq!(lost["rows"].as_array().unwrap().len(), 3);
        assert!(lost["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r[2].is_null() && r[5] == true));
        s.power.value = Some(false);
        s.wow.value = Some(false);
        s.radios.as_mut().unwrap().channels.clear();
        let returned = tick(&s);
        assert_eq!(returned["deleted"], json!([[RADIO, "1"]]));
        assert_eq!(returned["rows"].as_array().unwrap().len(), 2);
        assert!(returned["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r[2] == false && r[5] == true));
    }
}
