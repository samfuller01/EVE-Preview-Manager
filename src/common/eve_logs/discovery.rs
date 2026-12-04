use std::path::PathBuf;

/// Locate the parent directory of EVE's Gamelogs and Chatlogs.
pub fn find_logs_root() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("EVE_LOGS_DIR") {
        return Some(PathBuf::from(path));
    }

    let home = dirs::home_dir()?;
    let prefixes = [
        ".local/share/Steam/steamapps/compatdata/8500/pfx",
        ".steam/steam/steamapps/compatdata/8500/pfx",
        ".var/app/com.valvesoftware.Steam/data/Steam/steamapps/compatdata/8500/pfx",
        "Games/eve-online",
        ".wine",
    ];
    let user = home.file_name()?.to_str()?;
    std::iter::once(home.join("Documents/EVE/logs"))
        .chain(prefixes.into_iter().flat_map(|prefix| {
            let users = home.join(prefix).join("drive_c/users");
            ["steamuser", user].into_iter().flat_map(move |name| {
                let profile = users.join(name);
                ["Documents", "My Documents"]
                    .map(|documents| profile.join(documents).join("EVE/logs"))
            })
        }))
        .find(|root| root.join("Gamelogs").is_dir() || root.join("Chatlogs").is_dir())
}
