use crate::args::GlobalArgs;
use crate::exit::CommandError;
use crate::resolve_root;
use std::fs;
use std::io::Write;

const EXAMPLE_TOML: &str = r#"schema = 1
name = "example"

[run]
command = "echo hello from {x}"
warmup = 0
repetitions = 1

[matrix]
x = ["world"]
"#;

const KILN_GITIGNORE: &str = "# Kiln internal state - do not edit\n*\n!.gitignore\n";

pub fn execute(global: &GlobalArgs) -> Result<(), CommandError> {
    let root = resolve_root(global)?;

    // Create experiments/example.toml idempotently.
    let experiments_dir = root.join("experiments");
    let example_path = experiments_dir.join("example.toml");
    if example_path.exists() {
        eprintln!("experiments/example.toml already exists, skipping.");
    } else {
        fs::create_dir_all(&experiments_dir)?;
        let mut f = fs::File::create(&example_path)?;
        f.write_all(EXAMPLE_TOML.as_bytes())?;
        eprintln!("created experiments/example.toml");
    }

    // Create .kiln/.gitignore if absent.
    let kiln_dir = root.join(".kiln");
    let gitignore_path = kiln_dir.join(".gitignore");
    if !gitignore_path.exists() {
        fs::create_dir_all(&kiln_dir)?;
        let mut f = fs::File::create(&gitignore_path)?;
        f.write_all(KILN_GITIGNORE.as_bytes())?;
        eprintln!("created .kiln/.gitignore");
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn init_creates_example_toml_and_kiln_gitignore() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();

        let global = GlobalArgs {
            root: Some(root.to_path_buf()),
            format: crate::args::OutputFormat::Human,
        };
        execute(&global).unwrap();

        assert!(root.join("experiments/example.toml").exists());
        assert!(root.join(".kiln/.gitignore").exists());

        let content = fs::read_to_string(root.join("experiments/example.toml")).unwrap();
        assert!(content.contains("schema = 1"));
        assert!(content.contains("name = \"example\""));

        let gi = fs::read_to_string(root.join(".kiln/.gitignore")).unwrap();
        assert!(gi.contains("*"));
    }

    #[test]
    fn init_is_idempotent() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();

        let global = GlobalArgs {
            root: Some(root.to_path_buf()),
            format: crate::args::OutputFormat::Human,
        };

        // First run creates files.
        execute(&global).unwrap();
        let first_content = fs::read_to_string(root.join("experiments/example.toml")).unwrap();

        // Second run should not overwrite.
        execute(&global).unwrap();
        let second_content = fs::read_to_string(root.join("experiments/example.toml")).unwrap();

        assert_eq!(first_content, second_content);
    }

    #[test]
    fn init_does_not_overwrite_existing_example() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();

        fs::create_dir_all(root.join("experiments")).unwrap();
        fs::write(root.join("experiments/example.toml"), "custom").unwrap();

        let global = GlobalArgs {
            root: Some(root.to_path_buf()),
            format: crate::args::OutputFormat::Human,
        };
        execute(&global).unwrap();

        let content = fs::read_to_string(root.join("experiments/example.toml")).unwrap();
        assert_eq!(content, "custom");
    }
}
