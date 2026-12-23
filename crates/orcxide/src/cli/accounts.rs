//! Adding and removing the accounts of the configuration. The rest of the file, comments too, stays.

use std::fs;
use std::path::Path;

use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, value};

use crate::config::Account;

fn read(file: &Path) -> Result<DocumentMut, String> {
    let text = match fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("{}: {error}", file.display())),
    };
    text.parse()
        .map_err(|error| format!("{}: {error}", file.display()))
}

fn accounts(document: &mut DocumentMut) -> Result<&mut ArrayOfTables, String> {
    let agents = document.entry("agents").or_insert_with(|| {
        let mut table = Table::new();
        table.set_implicit(true);
        Item::Table(table)
    });
    agents
        .as_table_mut()
        .ok_or("agents is not a table")?
        .entry("accounts")
        .or_insert_with(|| Item::ArrayOfTables(ArrayOfTables::new()))
        .as_array_of_tables_mut()
        .ok_or_else(|| "agents.accounts is not written as [[agents.accounts]]".to_owned())
}

fn is(table: &Table, agent: &str, name: &str) -> bool {
    let holds = |key, text| table.get(key).and_then(Item::as_str) == Some(text);
    holds("agent", agent) && holds("name", name)
}

fn write(file: &Path, document: &DocumentMut) -> Result<(), String> {
    if let Some(directory) = file.parent() {
        fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    }
    fs::write(file, document.to_string()).map_err(|error| format!("{}: {error}", file.display()))
}

pub fn add(file: &Path, agent: &str, name: &str, directory: &Path) -> Result<(), String> {
    if Account::variable(agent).is_none() {
        return Err(format!("{agent} has no accounts: claude or codex"));
    }
    if name.is_empty() {
        return Err("an account needs a name".to_owned());
    }
    let mut document = read(file)?;
    let list = accounts(&mut document)?;
    if list.iter().any(|table| is(table, agent, name)) {
        return Err(format!("{agent} has an account {name} already"));
    }
    let mut table = Table::new();
    table.insert("agent", value(agent));
    table.insert("name", value(name));
    table.insert("directory", value(directory.to_string_lossy().as_ref()));
    list.push(table);
    write(file, &document)
}

pub fn remove(file: &Path, agent: &str, name: &str) -> Result<(), String> {
    let mut document = read(file)?;
    let list = accounts(&mut document)?;
    let at = list
        .iter()
        .position(|table| is(table, agent, name))
        .ok_or_else(|| format!("{agent} has no account {name}"))?;
    list.remove(at);
    write(file, &document)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounts_are_added_and_removed_and_the_rest_stays() {
        let file = std::env::temp_dir()
            .join(format!("orcxide-accounts-{}", std::process::id()))
            .join("config.toml");
        write(&file, &"# mine\nfont = \"x\"\n".parse().expect("TOML")).expect("write");
        add(&file, "claude", "work", Path::new("/w")).expect("add");
        assert!(add(&file, "claude", "work", Path::new("/w")).is_err());
        assert!(add(&file, "gemini", "work", Path::new("/w")).is_err());
        let text = fs::read_to_string(&file).expect("read");
        assert!(text.starts_with("# mine\nfont = \"x\"\n"), "{text}");
        assert!(
            text.contains("[[agents.accounts]]\nagent = \"claude\""),
            "{text}"
        );
        remove(&file, "claude", "work").expect("remove");
        assert!(remove(&file, "claude", "work").is_err());
        let text = fs::read_to_string(&file).expect("read");
        assert!(!text.contains("work") && text.contains("# mine"), "{text}");
        fs::remove_dir_all(file.parent().expect("directory")).expect("remove");
    }
}
