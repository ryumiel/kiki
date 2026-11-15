//! Development device substitute. All framing, admission and projection code is production code.
#[cfg(target_os = "macos")]
mod peer {
    use futures_util::future::BoxFuture;
    use kiki_api::integration_admin::*;
    use serde_json::json;
    use std::{
        path::{Path, PathBuf},
        sync::{
            atomic::{AtomicU32, Ordering},
            Arc,
        },
        time::Duration,
    };
    struct Devices {
        projections: ProjectionOwner,
        root: PathBuf,
        mode: String,
        counter: AtomicU32,
        snapshots: AtomicU32,
    }
    impl AdminOwner for Devices {
        fn capabilities(&self) -> Vec<String> {
            vec!["show".into(), "history".into()]
        }
        fn runtime(&self) -> (Option<String>, bool) {
            (Some("substitute-runtime".into()), true)
        }
        fn admit_subscription(&self) -> Result<(), AdminError> {
            if self.mode == "pre_snapshot" {
                let owner = self.projections.clone();
                let root = self.root.clone();
                tokio::spawn(async move {
                    // Registration and ready acknowledgement precede this spawned source callback.
                    let published = owner
                        .publish(
                            "devices",
                            Some("substitute-runtime".into()),
                            json!({"count":1}).as_object().unwrap().clone(),
                        )
                        .is_ok();
                    let _ = std::fs::write(root.join("pre-event"), published.to_string());
                });
            }
            if self.mode == "subscription_failure" {
                Err(AdminError::Unavailable)
            } else {
                Ok(())
            }
        }
        fn snapshot<'a>(
            &'a self,
            owner: &'a ProjectionOwner,
            domains: Vec<String>,
            identity: Identity,
        ) -> BoxFuture<'a, Result<Vec<Projection>, AdminError>> {
            let snapshot = if self.mode == "pre_snapshot" {
                None
            } else {
                Some(owner.snapshot(&domains, &identity))
            };
            let number = self.snapshots.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                if self.mode == "pre_snapshot" {
                    tokio::task::yield_now().await;
                }
                let snapshot = snapshot.unwrap_or_else(|| owner.snapshot(&domains, &identity));
                std::fs::write(self.root.join("snapshot-start"), number.to_string())?;
                if self.mode == "failed_recovery" && number > 0 {
                    return Err(AdminError::Unavailable);
                }
                if self.mode == "churn" {
                    self.projections.invalidate("devices")?;
                }
                if self.mode == "hydration_overflow" && number == 0 {
                    let owner = owner.clone();
                    tokio::spawn(async move {
                        for n in 0..300 {
                            let _ = owner.publish(
                                "devices",
                                Some("substitute-runtime".into()),
                                json!({"count":n}).as_object().unwrap().clone(),
                            );
                            tokio::time::sleep(Duration::from_millis(2)).await;
                        }
                    });
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                } else if self.mode == "delayed_snapshot"
                    || self.mode == "churn"
                    || (self.mode == "dirty_refresh" && number > 0)
                {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                }
                snapshot
            })
        }
        fn handle(&self, request: Request) -> BoxFuture<'_, Result<DomainReply, AdminError>> {
            Box::pin(async move {
                match request.operation() {
                    "show"=>{
                        let count=self.counter.fetch_add(1,Ordering::SeqCst)+1;
                        std::fs::write(self.root.join("effects"),count.to_string())?;
                        if self.mode=="peer_exit" {std::process::exit(0);}
                        if self.mode=="interrupted_response" {std::future::pending::<()>().await;}
                        if self.mode=="timeout" {tokio::time::sleep(Duration::from_secs(12)).await;}
                        if self.mode=="outbound_overflow" {
                            for n in 0..300 {self.projections.publish("devices",Some("substitute-runtime".into()),json!({"count":n}).as_object().unwrap().clone())?;}
                        } else {
                            let runtime=if self.mode=="runtime_replacement"||self.mode=="old_callback"||self.mode=="multi_domain_restart" {"replacement-runtime"}else{"substitute-runtime"};
                            self.projections.publish("devices",Some(runtime.into()),json!({"count":count}).as_object().unwrap().clone())?;
                        }
                        if self.mode=="multi_domain_restart" && count>1 {
                            self.projections.publish("other",Some("replacement-runtime".into()),json!({"count":count}).as_object().unwrap().clone())?;
                        }
                        if self.mode=="wrong_ack" {return Ok(DomainReply::new("ack",json!({"operation":"quit"}).as_object().unwrap().clone()));}
                        if self.mode=="wrong_family" {return Ok(DomainReply::new("history_reply",json!({"history":{"entries":[],"availability":"unknown","retained_from":null,"retained_to":null},"next_cursor":null}).as_object().unwrap().clone()));}
                        if self.mode=="old_callback" {
                            let owner=self.projections.clone();let root=self.root.clone();
                            tokio::spawn(async move {
                                tokio::time::sleep(Duration::from_millis(350)).await;
                                let rejected=owner.publish("devices",Some("substitute-runtime".into()),json!({"count":999}).as_object().unwrap().clone()).is_err();
                                let _=std::fs::write(root.join("old-callback"),rejected.to_string());
                            });
                        }
                        if self.mode=="failed_recovery" {self.projections.invalidate("devices")?;}
                        if self.mode=="dirty_refresh" {
                            self.projections.invalidate("devices")?;let owner=self.projections.clone();
                            tokio::spawn(async move {tokio::time::sleep(Duration::from_millis(300)).await;let _=owner.invalidate("devices");});
                        }
                        if self.mode=="delayed_reply" {tokio::time::sleep(Duration::from_millis(300)).await;self.projections.publish("devices",Some("substitute-runtime".into()),json!({"count":count+1}).as_object().unwrap().clone())?;tokio::time::sleep(Duration::from_millis(200)).await;}
                        Ok(DomainReply::new("ack",json!({"operation":"show"}).as_object().unwrap().clone()))
                    }
                    "history" if self.mode == "dcs_observation" => {
                        let entries = if request.value()["source"] == "radio" {
                            json!([{"source":"fixture-core","id":"1","data":{"text":"Captured radio"}}])
                        } else {
                            json!([])
                        };
                        let availability = if entries.as_array().is_some_and(|entries| entries.is_empty()) {"unavailable"} else {"unknown"};
                        Ok(DomainReply::new("history_reply",json!({"history":{"entries":entries,"availability":availability,"retained_from":null,"retained_to":null},"next_cursor":null}).as_object().unwrap().clone()))
                    }
                    "history"=>Ok(DomainReply::new("history_reply",json!({"history":{"entries":[],"availability":"unknown","retained_from":null,"retained_to":null},"next_cursor":null}).as_object().unwrap().clone())),
                    _=>Err(AdminError::Rejected("unsupported".into())),
                }
            })
        }
    }
    pub async fn run() -> Result<(), AdminError> {
        let args: Vec<String> = std::env::args().collect();
        let root = Path::new(args.get(1).ok_or(AdminError::InvalidFrame)?);
        let mode = args.get(2).cloned().unwrap_or_else(|| "normal".into());
        let endpoint = Endpoint::new(root)?;
        let credential = Credential::load(&root.join("credential"))?;
        let projections = ProjectionOwner::new();
        projections.publish(
            "devices",
            Some("substitute-runtime".into()),
            json!({"count":0}).as_object().unwrap().clone(),
        )?;
        if mode == "dcs_observation" {
            let domain = "dcs_observation";
            let runtime = Some("substitute-runtime".into());
            projections.publish(
                domain,
                runtime.clone(),
                json!({"runtime_ready":true,"flight":{"phase":"parked"}})
                    .as_object()
                    .unwrap()
                    .clone(),
            )?;
            let publisher = projections.clone();
            let root = root.to_owned();
            tokio::spawn(async move {
                loop {
                    if root.join("publish-dcs-transition").is_file() {
                        let _ = publisher.publish(
                            domain,
                            runtime,
                            json!({"runtime_ready":true,"flight":{"phase":"taxi"}})
                                .as_object()
                                .unwrap()
                                .clone(),
                        );
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            });
        }
        if mode == "multi_domain_restart" {
            projections.publish(
                "other",
                Some("substitute-runtime".into()),
                json!({"count":0}).as_object().unwrap().clone(),
            )?;
        }
        let owner = Arc::new(Devices {
            projections: projections.clone(),
            root: root.into(),
            mode,
            counter: AtomicU32::new(0),
            snapshots: AtomicU32::new(0),
        });
        let (_shutdown, receiver) = tokio::sync::watch::channel(false);
        println!("development peer pid={}", std::process::id());
        AdminServer::new(
            endpoint,
            "test-target".into(),
            credential,
            owner,
            projections,
        )?
        .serve(receiver)
        .await?;
        Ok(())
    }
}
#[cfg(target_os = "macos")]
#[tokio::main(flavor = "current_thread")]
async fn main() -> std::process::ExitCode {
    match peer::run().await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("development peer: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
#[cfg(not(target_os = "macos"))]
fn main() -> std::process::ExitCode {
    eprintln!("local administration development peer requires macOS");
    std::process::ExitCode::FAILURE
}
