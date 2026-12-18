//! Looking words up on the web: in the default web browser, with the search engine it is set to
//! use, where it can be told to; else with a plain search link.

/// How to have the browser started by `command` (its "open" command, as Windows keeps it)
/// search for `words` with its own search engine: its program and what to pass it. None for a
/// browser not known to take a search that way.
fn own_search(command: &str, words: &str) -> Option<(String, Vec<String>)> {
    let command = command.trim();
    let program = match command.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        None => command.split(' ').next()?,
    };
    let name = program.rsplit(['\\', '/']).next()?.to_lowercase();
    let in_opera = program.to_lowercase().contains("opera");
    let args = match name.as_str() {
        "firefox.exe" | "librewolf.exe" | "waterfox.exe" => vec!["-search".to_string(), words.to_string()],
        // Chromium's own: words after "? " are searched for, not taken for an address.
        "chrome.exe" | "msedge.exe" | "brave.exe" | "vivaldi.exe" | "chromium.exe" | "opera.exe" => {
            vec![format!("? {words}")]
        }
        "launcher.exe" if in_opera => vec![format!("? {words}")],
        _ => return None,
    };
    Some((program.to_string(), args))
}

/// `words` made safe to put in a web address.
fn encoded(words: &str) -> String {
    words
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (byte as char).to_string(),
            b' ' => "+".to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

#[cfg(windows)]
mod system {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    /// Without a console window flashing up.
    const NO_WINDOW: u32 = 0x0800_0000;

    /// The value `name` (the key's own when empty) of the registry key `key`.
    fn registry(key: &str, name: &str) -> Option<String> {
        let mut query = Command::new("reg");
        query.arg("query").arg(key).creation_flags(NO_WINDOW);
        if name.is_empty() {
            query.arg("/ve");
        } else {
            query.arg("/v").arg(name);
        }
        let output = query.output().ok().filter(|output| output.status.success())?;
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        // "    ProgId    REG_SZ    ChromeHTML"
        text.lines().find_map(|line| {
            let (_, value) = line.split_once("REG_SZ")?;
            Some(value.trim().to_string())
        })
    }

    /// How Windows opens a web address in the default browser: its "open" command.
    pub fn browser_command() -> Option<String> {
        let choice = r"HKCU\Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice";
        let program = registry(choice, "ProgId")?;
        registry(&format!(r"HKCR\{program}\shell\open\command"), "")
    }

    pub fn start(program: &str, args: &[String]) -> bool {
        Command::new(program).args(args).spawn().is_ok()
    }

    pub fn open_address(address: &str) -> bool {
        Command::new("rundll32")
            .arg("url.dll,FileProtocolHandler")
            .arg(address)
            .creation_flags(NO_WINDOW)
            .spawn()
            .is_ok()
    }
}

#[cfg(not(windows))]
mod system {
    use std::process::Command;

    pub fn browser_command() -> Option<String> {
        None
    }

    pub fn start(program: &str, args: &[String]) -> bool {
        Command::new(program).args(args).spawn().is_ok()
    }

    pub fn open_address(address: &str) -> bool {
        let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        Command::new(opener).arg(address).spawn().is_ok()
    }
}

/// Searches the web for `words` in the default browser, on a thread of its own as finding the
/// browser takes a moment.
pub fn search(words: String) {
    let _ = std::thread::Builder::new().name("cannotcut-web-search".to_string()).spawn(move || {
        let own = system::browser_command().and_then(|command| own_search(&command, &words));
        let searched = own.is_some_and(|(program, args)| system::start(&program, &args));
        if !searched {
            system::open_address(&format!("https://www.google.com/search?q={}", encoded(&words)));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browsers_search_with_their_own_engine() {
        let chrome = r#""C:\Program Files\Google\Chrome\Application\chrome.exe" --single-argument %1"#;
        assert_eq!(
            own_search(chrome, "Montserrat font"),
            Some((
                r"C:\Program Files\Google\Chrome\Application\chrome.exe".to_string(),
                vec!["? Montserrat font".to_string()]
            ))
        );
        let firefox = r#""C:\Program Files\Mozilla Firefox\firefox.exe" -osint -url "%1""#;
        assert_eq!(own_search(firefox, "x").map(|(_, args)| args), Some(vec!["-search".to_string(), "x".to_string()]));
        let opera = r#""C:\Users\me\AppData\Local\Programs\Opera GX\launcher.exe" -noautoupdate -- "%1""#;
        assert_eq!(own_search(opera, "x").map(|(_, args)| args), Some(vec!["? x".to_string()]));
        assert_eq!(own_search(r#""C:\Odd\browser.exe" "%1""#, "x"), None);
    }

    #[test]
    fn words_are_made_safe_for_an_address() {
        assert_eq!(encoded("Segoe UI & co"), "Segoe+UI+%26+co");
        assert_eq!(encoded("Noto Sans 日本"), "Noto+Sans+%E6%97%A5%E6%9C%AC");
    }
}
