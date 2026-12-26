//! Compare approved settings to the web service's evidence. Missing evidence
//! must never turn into a claim that access or recovery has been verified.
use super::*;
use trine_core::api::Problem;

#[derive(Serialize, Debug)]
pub(crate) struct Check {
    state: &'static str,
    sample_at: Option<i64>,
    issues: Vec<&'static str>,
}

fn fresh(at: Option<i64>) -> bool {
    at.is_some_and(|t| (0..=6).contains(&(now() - t)))
}

#[cfg(test)]
mod tests;

pub(crate) fn check(name: &str, g: &Gateway, at: Option<i64>, runtime: &Value) -> Check {
    let seen = &runtime["apps"][name];
    let mut result = Check {
        state: "observed",
        sample_at: at,
        issues: vec![],
    };
    if !fresh(at) {
        result.state = "stale";
        result
            .issues
            .push("No recent gateway sample. Check the web service.");
        return result;
    }
    if seen["born"] != g.born || seen["versions"] != json!(g.versions) {
        result.state = "pending";
        result.issues.push("The web service has not confirmed the current installation and policy versions. Check gateway again after propagation.");
        return result;
    }
    let datasets = &runtime["datasets"];
    if g.sources.reputation && datasets["reputation"]["ready"] != true {
        result.issues.push(
            "The required local IP reputation list is unavailable. Requests will be refused.",
        );
    }
    if !g.sources.deny_countries.is_empty() || !g.sources.allow_countries.is_empty() {
        let files = [&datasets["countries"], &datasets["mmdb"]];
        if !files.iter().any(|v| v["ready"] == true)
            || files
                .iter()
                .any(|v| v["ready"] != true && v["error"] != "missing")
        {
            result
                .issues
                .push("Required country data is missing or invalid. Requests will be refused.");
        }
    }
    if !g.identity.users.is_empty() && seen["identity"]["missing_enrollments"] != 0 {
        result.issues.push("At least one gateway enrollment is missing or could not be verified. Check credentials privately on the server.");
    }
    if g.filter.login.is_some()
        && seen["filter"]["active_lockouts"]
            .as_u64()
            .unwrap_or_default()
            > 0
    {
        result.issues.push("App login failures triggered a temporary lockout. Check the login route and shared client addresses.");
    }
    if !result.issues.is_empty() {
        result.state = "attention";
    }
    result
}

impl Engine {
    pub(crate) fn web_check(&self, name: &str, g: &Gateway) -> Check {
        let (at, observed) = lock(&self.traffic).runtime();
        check(name, g, at, &observed)
    }

    pub(crate) fn gateway_problems(
        &self,
        apps: &BTreeMap<String, App>,
        checks: &crate::store::Checks,
    ) -> std::result::Result<Vec<Problem>, String> {
        let (at, runtime) = lock(&self.traffic).runtime();
        let mut problems = vec![];
        let since = at.unwrap_or_else(now);
        for (name, app) in apps {
            if app.removed || app.manifest.web.is_none() || !checks.gateway.contains(&app.born) {
                continue;
            }
            let g = self.gateway(app).map_err(|e| e.message)?;
            if g.versions.is_empty() && g.blocks.is_empty() {
                continue;
            }
            let result = check(name, &g, at, &runtime);
            for text in result.issues {
                problems.push(Problem {
                    app: Some(name.clone()),
                    since,
                    text: text.into(),
                });
            }
        }
        if let Some((
            _,
            Action::Https {
                mode,
                port,
                url,
                hosts,
            },
        )) = self.https_setting().map_err(|e| e.message)?
            && mode != "disabled"
        {
            let seen = &runtime["https"];
            let selected = hostnames(hosts.as_deref().unwrap_or_default(), &titles(apps));
            let expected = HttpsPolicy {
                mode: mode.clone(),
                port,
            }
            .domains(&self.config, &selected);
            if !fresh(at)
                || url.as_ref() != Some(&self.config.url)
                || !expected.is_ok_and(|names| seen["domains"] == json!(names))
                || seen["mode"] != mode
                || seen["port"] != port
                || seen["listening"] != true
                || !seen["error"].is_null()
                || !matches!(seen["certificate"].as_str(), Some("deployed" | "local"))
            {
                problems.push(Problem{app:None,since,text:"The approved HTTPS listener and certificate are not confirmed. Inspect gateway before relying on HTTPS.".into()});
            }
        }
        Ok(problems)
    }
}
