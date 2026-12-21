use gossamer::{Rule, Setting, config::Config, engine};

#[test]
fn every_registered_rule_follows_its_preset_and_setting_contract() {
    let rules = engine::rules();
    for preset in ["none", "recommended", "all"] {
        let config: Config = toml::from_str(&format!("[rules]\npreset='{preset}'")).unwrap();
        let (_, _, _, policy) = config.compile(&rules).unwrap();
        for rule in &rules {
            let enabled = preset == "all" || (preset == "recommended" && rule.recommended);
            let expected = if enabled { rule.severity } else { "off" };
            assert_eq!(
                policy.severity(rule.id, None).unwrap(),
                expected,
                "{}",
                rule.id
            );
        }
    }
    for rule in &rules {
        for setting in rule.settings {
            let (valid, invalid) = match setting {
                Setting::Integer(_) => ("0".into(), "-1"),
                Setting::Boolean(_) => ("false".into(), "0"),
                Setting::Strings(_) => ("['Agent']".into(), "[1]"),
                Setting::TokenMap(_, choices) => {
                    (format!("{{Agent='{}'}}", choices[0]), "{Agent=true}")
                }
            };
            for (value, accepted) in [(valid.as_str(), true), (invalid, false)] {
                let text = format!("[rules.'{}']\n{} = {}", rule.id, setting.name(), value);
                let config: Config = toml::from_str(&text).unwrap();
                assert_eq!(config.compile(&[*rule]).is_ok(), accepted, "{text}");
            }
        }
    }
}

#[test]
fn invalid_registration_fails_before_a_scan() {
    const RULE: Rule = Rule::new("lab.check", "info", "Example");
    for invalid in [
        Rule::new("typo", "warning", "Example"),
        Rule::new("preset", "warn", "Reserved"),
        RULE.plugin(" "),
        RULE.settings(&[Setting::TokenMap("agents", &[])]),
        RULE.settings(&[Setting::Integer("max"), Setting::Boolean("max")]),
        RULE.settings(&[Setting::Strings("severity")]),
    ] {
        assert!(Config::default().compile(&[invalid]).is_err());
    }
    assert!(Config::default().compile(&[RULE, RULE]).is_err());
    let typo: Config = toml::from_str("[plugins]\nlab=false").unwrap();
    assert!(typo.compile(&[RULE]).is_err());
}

#[test]
fn disabling_a_plugin_skips_evaluation_even_under_a_path_override() {
    let check = gossamer::checks::Check {
        rule: Rule::new("lab.check", "info", "Example").plugin("lab"),
        evaluate: |_, _| panic!("disabled evaluator ran"),
    };
    let config: Config = toml::from_str(
        r#"
        [plugins]
        lab = false
        [rules]
        "lab.check" = "error"
        [[overrides]]
        paths = ["/docs/**"]
        rules = { "lab.check" = "error" }
    "#,
    )
    .unwrap();
    let (_, _, _, policy) = config.compile(&[check.rule]).unwrap();
    let url = url::Url::parse("https://example.org/docs/test").unwrap();
    assert_eq!(
        policy.severity(check.rule.id, Some(url.as_str())).unwrap(),
        "off"
    );
    assert!(check.run(&url, &Default::default(), &policy).is_none());
}

#[test]
fn inherited_agent_overrides_match_by_token_and_reject_ambiguous_entries() {
    let dir = tempfile::tempdir().unwrap();
    let child = dir.path().join("site.toml");
    std::fs::write(
        dir.path().join("base.toml"),
        "[rules.'aeo.access'.agents]\ngptbot='ignore'",
    )
    .unwrap();
    std::fs::write(
        &child,
        "extends='base.toml'\n[rules.'aeo.access'.agents]\nGPTBot='block'",
    )
    .unwrap();
    let (_, _, _, policy) = Config::read(&child)
        .unwrap()
        .compile(&engine::rules())
        .unwrap();
    let agents = policy.options["aeo.access"]["agents"].as_table().unwrap();
    assert_eq!(agents.len(), 1);
    assert_eq!(agents["gptbot"].as_str(), Some("block"));
    std::fs::write(
        &child,
        "[rules.'aeo.access'.agents]\ngptbot='ignore'\nGPTBot='block'",
    )
    .unwrap();
    assert!(Config::read(&child).is_err());
}
