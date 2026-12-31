//! Go computes a step. Only a separate, authenticated publication can grant a route.
use super::*;
use roxi_routing::{Choice, Memory, Pair, View};
use serde::{Deserialize, Serialize};

#[derive(Serialize)]
pub(crate) struct RouteStep {
    pub generation: u64,
    pub sequence: u64,
    pub begin: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub remembered: Vec<Memory>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Pair>,
    pub failed: bool,
    pub views: bool,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Publication {
    pub generation: u64,
    pub automatic: bool,
    pub choices: Vec<Choice>,
    pub remembered: Vec<Memory>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Probe {
    generation: u64,
    connection_id: String,
    host: String,
}

#[derive(Deserialize)]
pub(crate) struct RouteUpdate {
    pub generation: u64,
    pub memory: Vec<Memory>,
    pub views: Option<Vec<View>>,
    pub publish: Option<Publication>,
    pub probe: Option<Probe>,
}

impl RouteUpdate {
    fn validate(&self, step: &RouteStep) -> Result<()> {
        if let Some(update) = &self.publish {
            ensure!(
                update.generation == step.generation && update.automatic,
                "分流投递的会话不匹配"
            );
            if step.begin {
                ensure!(
                    update.choices.is_empty()
                        && update.remembered == self.memory
                        && self.memory.iter().all(|m| step.remembered.contains(m)),
                    "分流初始记录不匹配"
                );
            } else {
                ensure!(update.remembered.is_empty(), "不能重复载入分流记录");
            }
        }
        if step.begin {
            ensure!(
                self.publish.is_some() && self.probe.is_none(),
                "分流初始化失败"
            );
        } else if step.views {
            ensure!(self.views.is_some(), "缺少分流评估记录");
        }
        if let Some(probe) = &self.probe {
            ensure!(probe.generation == step.generation, "分流探测的会话不匹配");
        }
        Ok(())
    }
}

impl Core {
    /// A conflict means the monitor or a configuration change sealed this generation.
    pub fn route_step(&self, step: &RouteStep) -> Result<Option<RouteUpdate>> {
        let response = self
            .request(reqwest::Method::POST, "/proxies/HY2/route-step")
            .timeout(Duration::from_millis(900))
            .json(step)
            .send()?;
        if response.status() == StatusCode::CONFLICT {
            return Ok(None);
        }
        let update: RouteUpdate = response.error_for_status()?.json()?;
        if update.generation != step.generation {
            return Ok(None);
        }
        update.validate(step)?;
        Ok(Some(update))
    }

    pub fn publish_choices(&self, update: &Publication) -> Result<()> {
        self.request(reqwest::Method::PUT, "/proxies/HY2/route-choices")
            .timeout(Duration::from_secs(1))
            .json(update)
            .send()?
            .error_for_status()?;
        Ok(())
    }

    pub fn prepare_route_test(
        &self,
        probe: &Probe,
    ) -> impl FnOnce() -> Option<Pair> + Send + use<> {
        let req = self
            .request(reqwest::Method::POST, "/proxies/HY2/route-test")
            .timeout(Duration::from_secs(7))
            .json(probe);
        // Expired event, stale generation or busy detector is not a failed path.
        move || req.send().ok()?.error_for_status().ok()?.json().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn begin_cannot_introduce_a_route_or_an_unrequested_preference() -> Result<()> {
        let seed = Memory {
            host: "cdn.example.com".into(),
            process: "test.exe".into(),
            family: "v4".into(),
            pin: "8.8.8.8".into(),
            expires_ms: 0,
        };
        let mut request = RouteStep {
            generation: 1,
            sequence: 0,
            begin: true,
            views: false,
            remembered: vec![seed.clone()],
            result: None,
            failed: false,
        };
        let mut update: RouteUpdate = serde_json::from_value(json!({
            "generation":1,"memory":[seed],
            "publish":{"generation":1,"automatic":true,"choices":[],"remembered":[seed]}
        }))?;
        update.validate(&request)?;
        request.remembered.clear();
        assert!(update.validate(&request).is_err());
        request.remembered.push(seed);
        update.publish.as_mut().unwrap().choices = serde_json::from_value(json!([{
            "host":"cdn.example.com","process":"test.exe","slot":8,
            "mode":"direct","family":"v4","trialId":2,"ttlSecs":0
        }]))?;
        assert!(update.validate(&request).is_err());
        update.publish = None;
        assert!(update.validate(&request).is_err());
        Ok(())
    }

    #[test]
    fn route_update_round_trips_the_approved_publication_and_probe() -> Result<()> {
        let request = RouteStep {
            generation: 3,
            sequence: 8,
            begin: false,
            views: true,
            remembered: vec![],
            result: None,
            failed: false,
        };
        let publication = json!({
            "generation":3, "automatic":true, "remembered":[],
            "choices":[{"host":"cdn.example.com","process":"browser.exe","slot":8,
                "mode":"trial","family":"v4","trialId":2,"ttlSecs":600}]
        });
        let probe = json!({"generation":3,"connectionId":"one","host":"second.example.com"});
        let mut update: RouteUpdate = serde_json::from_value(json!({
            "generation":3,"publish":publication,"probe":probe,"memory":[],
            "views":[{"target":{"host":"cdn.example.com","process":"browser.exe"},
                "mode":"trial","remaining":3,"tested":1,"directOk":1,"proxyOk":1,
                "directMs":50,"proxyMs":100,"hint":"hold","advice":"hold",
                "cooling":false,"rechecking":false,
                "comparison":{"stage":"download","directN":0,"proxyN":1,
                    "direct":0,"proxy":524288,"family":"v4","advice":"hold"}}]
        }))?;
        update.validate(&request)?;
        assert_eq!(serde_json::to_value(&update.publish)?, publication);
        assert_eq!(serde_json::to_value(&update.probe)?, probe);
        let row = &update.views.as_ref().unwrap()[0];
        assert_eq!(row.comparison.stage, roxi_routing::Stage::Download);
        assert_eq!(row.mode, roxi_routing::Mode::Trial);
        update.probe.as_mut().unwrap().generation = 2;
        assert!(update.validate(&request).is_err());
        update.probe = None;
        update.publish.as_mut().unwrap().generation = 2;
        assert!(update.validate(&request).is_err());
        update.publish.as_mut().unwrap().generation = 3;
        update.publish.as_mut().unwrap().automatic = false;
        assert!(update.validate(&request).is_err());
        Ok(())
    }
}
