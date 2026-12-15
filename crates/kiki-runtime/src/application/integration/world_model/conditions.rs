use super::{BTreeSet, Publisher};
use kiki_api::world_model::{ConditionSamples, LuaSamples};
use kiki_core::navigation::ReferenceSource;
use serde_json::{json, Value};

impl Publisher {
    pub(super) fn capture_conditions(
        &mut self,
        samples: &ConditionSamples,
        lua: Option<LuaSamples>,
    ) {
        let fuel = lua.map(|s| s.fuel_lb).unwrap_or_default();
        let source = lua.map_or_else(
            || "lua:unavailable".to_owned(),
            |s| format!("lua:{}", s.source_generation),
        );
        self.observe(
            ("fuel".into(), None),
            Some((
                json!(fuel.value),
                fuel.observed_at_ms,
                format!("{source}:{}", fuel.continuity),
            )),
        );
        let panel = format!("bios:{}", samples.panel_generation);
        self.observe(
            ("selected".into(), None),
            Some((
                json!(samples.selected),
                samples.selected_at_ms,
                panel.clone(),
            )),
        );

        let mut missing: BTreeSet<_> = self
            .current
            .keys()
            .filter(|k| {
                matches!(
                    k.0.as_str(),
                    "warning" | "destination.name" | "destination.eta"
                )
            })
            .cloned()
            .collect();
        // Keep the last complete Core roster independent of wire capacity.
        // A dropped family has no rows in current to drive the missing pass.
        for id in self.incarnations.keys().filter(|id| {
            samples
                .complete_families
                .iter()
                .any(|(s, _, _)| id.starts_with(s.prefix()))
        }) {
            for field in ["destination.name", "destination.eta"] {
                missing.insert((field.into(), Some(id.clone())));
            }
        }
        for d in &samples.destinations {
            let replaced = self
                .incarnations
                .insert(d.id.clone(), d.incarnation)
                .is_some_and(|old| old != d.incarnation);
            let proof = format!("nav:{}:{}", d.generation, d.incarnation);
            let mut eta_proof = format!("{proof}:{source}:{}", samples.eta_continuity);
            if let Some(revision) = samples.cap_speed_revision {
                eta_proof.push_str(&format!(":cap:{revision}"));
            }
            if let Some((origin, revision)) = d.coordinate {
                eta_proof.push_str(&format!(":{origin}:{revision}"));
            }
            for (field, value, at, evidence) in [
                ("destination.name", json!(d.label), d.at_ms, proof.clone()),
                (
                    "destination.eta",
                    json!(d.eta_minutes),
                    d.eta_at_ms,
                    eta_proof,
                ),
            ] {
                let key = (field.to_owned(), Some(d.id.clone()));
                missing.remove(&key);
                if replaced {
                    self.observe(key.clone(), None);
                }
                self.observe(key, Some((value, at, evidence)));
            }
        }
        for w in &samples.warnings {
            let key = ("warning".into(), Some(w.id.clone()));
            missing.remove(&key);
            self.observe(
                key,
                Some((
                    json!(w.active),
                    w.at_ms,
                    format!("{panel}:{}", w.continuity),
                )),
            );
        }
        for key in missing {
            let id = key.1.as_deref().expect("targeted field");
            if key.0.starts_with("destination.")
                && samples
                    .complete_families
                    .iter()
                    .any(|(family, _, _)| id.starts_with(family.prefix()))
            {
                self.incarnations.remove(id);
                self.observe(key, None);
            } else {
                self.observe(key, Some((Value::Null, 0, "unavailable".into())));
            }
        }
        let excluded = self.bound_target_sets();
        for family in [
            ReferenceSource::OwnshipRoute,
            ReferenceSource::TerrainAirfield,
        ] {
            let coverage = samples
                .complete_families
                .iter()
                .find(|(s, _, _)| *s == family && !excluded.contains(&s.prefix()));
            let (at, proof) = coverage.map_or((0, "unavailable".into()), |(_, at, generation)| {
                (*at, format!("nav:{generation}"))
            });
            self.observe(
                ("destination.complete".into(), Some(family.id().into())),
                Some((json!(coverage.is_some()), at, proof)),
            );
        }
    }

    // Keep complete families together. Reserve space for the frame envelope
    // and all singles. Old uncertain IDs can also accumulate across retunes.
    fn bound_target_sets(&mut self) -> Vec<&'static str> {
        let mut excluded = Vec::new();
        let mut remaining = 60 * 1024;
        let mut count = 0;
        for prefix in ["PLT_", "steer:", "tacan:", "route:", "airfield:"] {
            let matches =
                |key: &super::Key| key.1.as_deref().is_some_and(|id| id.starts_with(prefix));
            let mut bytes = 0;
            let mut rows = 0;
            for (key, s) in self.current.iter().filter(|(key, _)| matches(key)) {
                // false is the longer break flag. Include the row separator.
                bytes += serde_json::to_vec(&(&key.0, &key.1, &s.value, s.at, &s.proof, false))
                    .expect("JSON row")
                    .len()
                    + 1;
                rows += 1;
            }
            if bytes <= remaining && count + rows <= 1000 {
                remaining -= bytes;
                count += rows;
                continue;
            }
            if self.sent.keys().any(matches) {
                self.snapshot = true;
            }
            self.current.retain(|key, _| !matches(key));
            if !matches!(prefix, "route:" | "airfield:") {
                self.incarnations.retain(|id, _| !id.starts_with(prefix));
            }
            excluded.push(prefix);
        }
        excluded
    }
}
