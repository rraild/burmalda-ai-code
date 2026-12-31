use anyhow::{Context as _, Result, bail, ensure};
use serde_json::Value;
use std::path::{Path, PathBuf};

const MAX_INSTRUCTION_FILE: usize = 32_768;
const MAX_INSTRUCTIONS: usize = 65_536;
const MAX_SKILL_FILE: usize = 100_000;

#[derive(Clone)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    pub scope: &'static str,
}

pub struct Context {
    pub instructions: Vec<(String, String)>,
    pub skills: Vec<Skill>,
}

fn home_base(home: Option<&Path>) -> Option<PathBuf> {
    home.map(|h| h.join(".burmalda"))
}

fn read_limited(path: &Path, limit: usize) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > limit as u64 {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() > limit || bytes.contains(&0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn push_instructions(out: &mut Vec<(String, String)>, label: String, path: &Path) {
    if let Some(text) = read_limited(path, MAX_INSTRUCTION_FILE) {
        let text = text.trim();
        if !text.is_empty() {
            out.push((label, text.to_owned()));
        }
    }
}

fn parse_skill(path: &Path, fallback_name: &str) -> Option<(String, String, String)> {
    let text = read_limited(path, MAX_SKILL_FILE)?;
    let lines: Vec<&str> = text.lines().collect();
    let mut name = None;
    let mut description = None;
    let mut body_skip = 0usize;
    if lines.first().is_some_and(|line| line.trim() == "---") {
        let mut closed = false;
        for (index, line) in lines.iter().enumerate().skip(1) {
            let trimmed = line.trim();
            if trimmed == "---" {
                body_skip = index + 1;
                closed = true;
                break;
            }
            let Some((key, value)) = trimmed.split_once(':') else {
                continue;
            };
            let value = value
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .trim()
                .to_owned();
            match key.trim() {
                "name" => name = Some(value),
                "description" => description = Some(value),
                _ => {}
            }
        }
        if !closed {
            body_skip = 0;
        }
    }
    let body = lines[body_skip..].join("\n");
    let name = name
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback_name.to_owned());
    let description = description
        .filter(|s| !s.is_empty())
        .or_else(|| {
            body.lines()
                .map(str::trim)
                .find(|line| !line.is_empty() && !line.starts_with('#'))
                .map(str::to_owned)
        })
        .unwrap_or_default();
    Some((name, description, body.trim().to_owned()))
}

fn scan_skills(dir: &Path, scope: &'static str, out: &mut Vec<Skill>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort();
    for skill_dir in dirs {
        let file = skill_dir.join("SKILL.md");
        let fallback = skill_dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let Some((name, description, _)) = parse_skill(&file, fallback) else {
            continue;
        };
        out.push(Skill {
            name,
            description,
            path: file,
            scope,
        });
    }
}

impl Context {
    pub fn load(root: &Path) -> Self {
        let home = dirs::home_dir();
        Self::load_with_home(root, home.as_deref())
    }

    pub fn load_with_home(root: &Path, home: Option<&Path>) -> Self {
        let mut instructions = Vec::new();
        if let Some(base) = home_base(home) {
            push_instructions(
                &mut instructions,
                "глобальные инструкции (~/.burmalda)".into(),
                &base.join("AGENTS.md"),
            );
            push_instructions(
                &mut instructions,
                "глобальные инструкции (~/.burmalda)".into(),
                &base.join("BURMALDA.md"),
            );
        }
        for (file, label) in [
            ("AGENTS.md", "инструкции проекта (AGENTS.md)"),
            ("BURMALDA.md", "инструкции проекта (BURMALDA.md)"),
        ] {
            push_instructions(&mut instructions, label.into(), &root.join(file));
        }
        let mut total = 0usize;
        instructions.retain_mut(|(_, text)| {
            if total >= MAX_INSTRUCTIONS {
                return false;
            }
            let room = MAX_INSTRUCTIONS - total;
            if text.chars().count() > room {
                *text = text.chars().take(room).collect();
                *text += "\n… инструкции обрезаны";
            }
            total += text.chars().count();
            true
        });
        let mut skills = Vec::new();
        if let Some(base) = home_base(home) {
            scan_skills(&base.join("skills"), "global", &mut skills);
        }
        scan_skills(
            &root.join(".burmalda").join("skills"),
            "project",
            &mut skills,
        );
        // Project skills override global ones with the same name.
        let mut by_name = std::collections::BTreeMap::new();
        for skill in skills {
            by_name.insert(skill.name.clone(), skill);
        }
        let skills = by_name.into_values().collect();
        Self {
            instructions,
            skills,
        }
    }

    pub fn prompt_section(&self) -> String {
        let mut out = String::new();
        if !self.instructions.is_empty() {
            out.push_str("\n\nИнструкции из AGENTS.md и BURMALDA.md (соблюдай их, если они не противоречат правилам безопасности и задаче пользователя):");
            for (label, text) in &self.instructions {
                out.push_str(&format!("\n\n[{label}]\n{text}"));
            }
        }
        if !self.skills.is_empty() {
            out.push_str("\n\nДоступные навыки (skills). Когда задача подходит под описание навыка, загрузи его полный текст инструментом skill {\"name\": \"...\"} и следуй ему:");
            for skill in &self.skills {
                let description = if skill.description.is_empty() {
                    String::new()
                } else {
                    format!(" — {}", skill.description)
                };
                out.push_str(&format!(
                    "\n- {} ({}){}",
                    skill.name, skill.scope, description
                ));
            }
        }
        out
    }

    pub fn skill(&self, name: &str) -> Option<&Skill> {
        self.skills
            .iter()
            .find(|skill| skill.name.eq_ignore_ascii_case(name.trim()))
    }
}

// Called by the `skill` tool: discover skills fresh so a newly added SKILL.md
// works without restarting the app.
pub fn skill_text(root: &Path, name: &str) -> Result<String> {
    ensure!(!name.trim().is_empty(), "Не указано имя навыка");
    let context = Context::load(root);
    let Some(skill) = context.skill(name) else {
        let available = context
            .skills
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        if available.is_empty() {
            bail!(
                "Навыки не найдены. Добавьте SKILL.md в .burmalda/skills/ или ~/.burmalda/skills/."
            );
        }
        bail!("Навык не найден: {name}. Доступны: {available}");
    };
    let text = read_limited(&skill.path, MAX_SKILL_FILE)
        .with_context(|| format!("Не удалось прочитать навык {}", skill.name))?;
    let body = parse_skill(&skill.path, &skill.name)
        .map(|(_, _, body)| body)
        .unwrap_or_else(|| text.clone());
    let mut output = format!("Навык: {} ({})\n\n{body}", skill.name, skill.scope);
    if output.chars().count() > MAX_SKILL_FILE {
        output = output.chars().take(MAX_SKILL_FILE).collect();
        output.push_str("\n… навык обрезан");
    }
    Ok(output)
}

pub fn skill_tool(root: &Path, args: &Value) -> Result<String> {
    let name = args["name"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("Не указано имя навыка"))?;
    skill_text(root, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_global_and_project_instructions_and_skills() {
        let root = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("AGENTS.md"), "project agent rule\n").unwrap();
        std::fs::write(root.path().join("BURMALDA.md"), "project burmalda rule\n").unwrap();
        let global = home.path().join(".burmalda");
        std::fs::create_dir_all(global.join("skills/review")).unwrap();
        std::fs::write(global.join("AGENTS.md"), "global agent rule\n").unwrap();
        std::fs::write(
            global.join("skills/review/SKILL.md"),
            "---\nname: review\ndescription: \"Review code carefully\"\n---\n# Review\nRead the diff.\n",
        )
        .unwrap();
        let project_skills = root.path().join(".burmalda/skills/deploy");
        std::fs::create_dir_all(&project_skills).unwrap();
        std::fs::write(
            project_skills.join("SKILL.md"),
            "---\nname: deploy\ndescription: Deploy the app\n---\nRun the deploy script.\n",
        )
        .unwrap();
        // Same name in project wins over global.
        let override_skill = root.path().join(".burmalda/skills/review");
        std::fs::create_dir_all(&override_skill).unwrap();
        std::fs::write(
            override_skill.join("SKILL.md"),
            "---\nname: review\ndescription: Project review\n---\nProject review body.\n",
        )
        .unwrap();
        let ctx = Context::load_with_home(root.path(), Some(home.path()));
        assert_eq!(ctx.instructions.len(), 3);
        assert_eq!(ctx.skills.len(), 2);
        assert_eq!(ctx.skills[0].name, "deploy");
        assert_eq!(ctx.skills[1].name, "review");
        assert_eq!(ctx.skills[1].scope, "project");
        assert_eq!(ctx.skills[1].description, "Project review");
        assert!(ctx.skill("REVIEW").is_some());
        assert!(ctx.skill("missing").is_none());
        let section = ctx.prompt_section();
        assert!(section.contains("global agent rule"));
        assert!(section.contains("project agent rule"));
        assert!(section.contains("project burmalda rule"));
        assert!(section.contains("- deploy (project) — Deploy the app"));
        assert!(section.contains("- review (project) — Project review"));
    }

    #[test]
    fn skill_tool_returns_body_and_reports_unknown() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join(".burmalda/skills/plan");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("SKILL.md"),
            "---\nname: plan\ndescription: Planning\n---\n# Plan\n1. Think\n",
        )
        .unwrap();
        let out = skill_tool(root.path(), &serde_json::json!({"name": "plan"})).unwrap();
        assert!(out.contains("# Plan\n1. Think"), "{out}");
        assert!(!out.contains("description:"), "{out}");
        let err = skill_tool(root.path(), &serde_json::json!({"name": "nope"}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("plan"), "{err}");
        assert!(skill_tool(root.path(), &serde_json::json!({})).is_err());
    }

    #[test]
    fn skill_without_frontmatter_uses_directory_name_and_first_line() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join(".burmalda/skills/plain");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("SKILL.md"),
            "# Heading\n\nPlain description line\nMore\n",
        )
        .unwrap();
        let ctx = Context::load_with_home(root.path(), None);
        assert_eq!(ctx.skills.len(), 1);
        assert_eq!(ctx.skills[0].name, "plain");
        assert_eq!(ctx.skills[0].description, "Plain description line");
    }
}
