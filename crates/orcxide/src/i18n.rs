//! The text of the window in the language of the configuration. The English text is the key; what has no translation
//! is shown as it is.

use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    /// The language of the system, when there is a translation for it.
    #[default]
    #[serde(rename = "system")]
    System,
    #[serde(rename = "en")]
    English,
    #[serde(rename = "ja")]
    Japanese,
}

// Texts are also made away from the thread that draws the window, so the language is one for the process. In a test
// each thread has its own, so that a test that chooses a language leaves the others alone.
#[cfg(not(test))]
static JAPANESE_CHOSEN: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
thread_local! {
    static JAPANESE_CHOSEN: AtomicBool = const { AtomicBool::new(false) };
}

fn chosen() -> Language {
    #[cfg(not(test))]
    let japanese = JAPANESE_CHOSEN.load(Ordering::Relaxed);
    #[cfg(test)]
    let japanese = JAPANESE_CHOSEN.with(|chosen| chosen.load(Ordering::Relaxed));
    if japanese {
        Language::Japanese
    } else {
        Language::English
    }
}

/// The language of the system, as `LC_ALL`, `LC_MESSAGES` and `LANG` say it, in that order.
fn of_system(variable: impl Fn(&str) -> Option<String>) -> Language {
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|name| variable(name).filter(|value| !value.is_empty()))
        .unwrap_or_default();
    if locale.split(['_', '.', '@']).next() == Some("ja") {
        Language::Japanese
    } else {
        Language::English
    }
}

pub fn set_language(language: Language) {
    let language = match language {
        // What a test sees does not depend on who runs it.
        Language::System if cfg!(test) => Language::English,
        Language::System => of_system(|name| std::env::var(name).ok()),
        chosen => chosen,
    };
    let japanese = language == Language::Japanese;
    #[cfg(not(test))]
    JAPANESE_CHOSEN.store(japanese, Ordering::Relaxed);
    #[cfg(test)]
    JAPANESE_CHOSEN.with(|chosen| chosen.store(japanese, Ordering::Relaxed));
}

/// `text` in the chosen language.
pub fn tr(text: &'static str) -> &'static str {
    match chosen() {
        Language::English | Language::System => text,
        Language::Japanese => JAPANESE
            .iter()
            .find_map(|&(english, japanese)| (english == text).then_some(japanese))
            .unwrap_or(text),
    }
}

/// [`tr`] of `template`, with each `{}` replaced by the next of `parts`.
pub fn trf(template: &'static str, parts: &[&str]) -> String {
    let mut pieces = tr(template).split("{}");
    let mut said = pieces.next().unwrap_or_default().to_owned();
    for (at, piece) in pieces.enumerate() {
        said.push_str(parts.get(at).copied().unwrap_or_default());
        said.push_str(piece);
    }
    said
}

const JAPANESE: &[(&str, &str)] = &[
    ("{} is not a status", "{} は状態の名前ではありません"),
    (
        "there is no home directory",
        "ホームディレクトリがありません",
    ),
    (
        "there is no directory for the daemon",
        "デーモン用のディレクトリがありません",
    ),
    (
        "the daemon could not be started: {}",
        "デーモンを起動できませんでした: {}",
    ),
    (
        "{} is not a schedule: give `minute hour day month weekday`",
        "{} は予定の書式ではありません: `分 時 日 月 曜日` で指定してください",
    ),
    (
        "remotes: {} is not a host",
        "remotes: {} はホスト名ではありません",
    ),
    (
        "remotes {}: the repository is an absolute path on that host",
        "remotes {}: repository はそのホスト上の絶対パスで指定してください",
    ),
    (
        "remotes {}: there is no port 0",
        "remotes {}: ポート 0 は使えません",
    ),
    (
        "{} is not empty: is it mounted already?",
        "{} が空ではありません。すでにマウントされていませんか?",
    ),
    ("sshfs failed for {}", "{} の sshfs が失敗しました"),
    (
        "font.size must be between 4 and 200",
        "font.size は 4 から 200 の間にしてください",
    ),
    (
        "font.line_height must be between 0.8 and 3",
        "font.line_height は 0.8 から 3 の間にしてください",
    ),
    (
        "cleanup.idle_days must be at least 1",
        "cleanup.idle_days は 1 以上にしてください",
    ),
    (
        "agents.accounts {}: the agent is claude or codex, and the directory is an absolute path",
        "agents.accounts {}: agent は claude か codex、directory は絶対パスにしてください",
    ),
    (
        "agents.settings.{}: there is no such agent",
        "agents.settings.{}: そのエージェントはありません",
    ),
    (
        "A PDF is shown with pdftoppm of poppler-utils, which is not installed",
        "PDF の表示には poppler-utils の pdftoppm が必要ですが、入っていません",
    ),
    (
        "Sound and video are shown with ffmpeg, which is not installed",
        "音声と動画の表示には ffmpeg が必要ですが、入っていません",
    ),
    (
        "A diagram is drawn with mmdc of mermaid-cli, which is not installed",
        "図の描画には mermaid-cli の mmdc が必要ですが、入っていません",
    ),
    ("no window is open", "開いているウィンドウがありません"),
    ("the daemon is gone", "デーモンがいなくなりました"),
    ("the daemon did not answer", "デーモンが応答しませんでした"),
    (
        "{}: the trackers are linear and jira",
        "{}: トラッカーは linear か jira です",
    ),
    ("the answer is not JSON", "応答が JSON ではありません"),
    (
        "{}: not the key of an issue",
        "{} は Issue のキーではありません",
    ),
    ("the answer has no {}", "応答に {} がありません"),
    (
        "the answer has no list of issues",
        "応答に Issue の一覧がありません",
    ),
    ("the answer has no states", "応答に状態がありません"),
    ("{} cannot be moved to {}", "{} は {} に移せません"),
    (
        "Linear did not make the change",
        "Linear が変更を行いませんでした",
    ),
    (
        "the address of origin names no repository",
        "origin のアドレスからリポジトリが分かりません",
    ),
    (
        "a token or an address has a control character",
        "トークンかアドレスに制御文字があります",
    ),
    ("of this repository", "このリポジトリのもの"),
    ("asks for input", "入力を待っています"),
    ("is done", "完了しました"),
    ("working", "作業中"),
    ("done", "完了"),
    ("running", "実行中"),
    (
        "too large to be edited here ({} bytes)",
        "大きすぎてここでは編集できません({} バイト)",
    ),
    ("not a text in UTF-8", "UTF-8 のテキストではありません"),
    ("not a text", "テキストではありません"),
    ("{} is not installed", "{} は入っていません"),
    (
        "there is no agent in this tab",
        "このタブにエージェントはいません",
    ),
    ("{} is not a table", "{} はテーブルではありません"),
    (
        "keybindings: there is no action {}",
        "keybindings: {} という操作はありません",
    ),
    (
        "keybindings.{}: {} is not a key",
        "keybindings.{}: {} はキーではありません",
    ),
    (
        "keybindings.{}: {} needs Ctrl, Alt or Super, as it would be typed otherwise",
        "keybindings.{}: {} はそのままだと文字入力になるため、Ctrl・Alt・Super のいずれかが必要です",
    ),
    (
        "keybindings: {} is bound twice, once to {}",
        "keybindings: {} が重複しています。片方は {} です",
    ),
    (
        "neither claude nor codex is installed: set drafts.command",
        "claude も codex も入っていません。drafts.command を設定してください",
    ),
    ("{} gave no draft: {}", "{} が下書きを返しませんでした: {}"),
    ("just now", "たった今"),
    ("{} h idle", "{} 時間放置"),
    ("{} d idle", "{} 日放置"),
    ("unknown", "不明"),
    ("uncommitted changes", "未コミットの変更あり"),
    ("{} commits not merged", "未マージのコミット {} 件"),
    ("No match", "一致なし"),
    (
        "set external_editor in the settings first",
        "先に設定で external_editor を指定してください",
    ),
    (
        "The language of the window: that of the system, en or ja",
        "画面の言語: system(システムに合わせる)、en、ja",
    ),
    ("Terminal", "ターミナル"),
    ("Usage", "利用状況"),
    ("Edit workspace", "ワークスペースを編集"),
    (
        "Run the commands of this repository?",
        "このリポジトリのコマンドを実行しますか?",
    ),
    ("Add a project", "プロジェクトを追加"),
    ("Add", "追加"),
    ("Create a workspace", "ワークスペースを作成"),
    ("Create", "作成"),
    ("Cancel", "キャンセル"),
    ("No agent", "エージェントなし"),
    ("General", "一般"),
    ("Appearance", "外観"),
    ("Notifications", "通知"),
    ("Language", "言語"),
    ("Move", "移動"),
    ("Making the pages…", "ページを作成中…"),
    (
        "Only the first pages are shown; ↗ opens all of it",
        "最初のページだけを表示しています。全体は ↗ で開けます",
    ),
    (
        "None yet: make one with `orcxide automation add`",
        "まだありません。`orcxide automation add` で作れます",
    ),
    ("started", "開始"),
    ("skipped", "スキップ"),
    ("failed", "失敗"),
    ("missed", "実行できず"),
    ("Run now", "今すぐ実行"),
    ("now", "今"),
    ("Changes", "変更"),
    ("Stage all", "すべてステージ"),
    ("All values", "すべての値"),
    ("not set", "未設定"),
    (
        "Written as in the file; Enter saves. Most are used from the next start.",
        "ファイルと同じ書き方で、Enter で保存します。多くは次の起動から使われます。",
    ),
    ("(detached)", "(detached HEAD)"),
    ("no upstream", "upstream なし"),
    ("{} {}: started again", "{} {}: リセット済み"),
    (
        "{} {}: {}% used, resets in {}",
        "{} {}: {}% 使用、リセットまで {}",
    ),
    ("{} {}: {}% used", "{} {}: {}% 使用"),
    ("{} proc {} {}%", "{} プロセス {} {}%"),
    (
        "orca.yaml of this repository wants to run:",
        "このリポジトリの orca.yaml が実行しようとしているコマンド:",
    ),
    ("Vim keys", "Vim のキー操作"),
    (
        "Normal and insert mode in the built-in editor",
        "内蔵エディタのノーマルモードと挿入モード",
    ),
    ("Autosave", "自動保存"),
    ("Computer use", "コンピューター操作"),
    (
        "Let agents see the screen and use keys and the pointer, on sway and Hyprland",
        "エージェントに画面の確認とキー・ポインター操作を許す(sway と Hyprland)",
    ),
    ("Theme", "テーマ"),
    ("Desktop notifications", "デスクトップ通知"),
    ("Keep awake", "スリープさせない"),
    ("Back to app", "アプリに戻る"),
    ("Search", "検索"),
    ("Projects", "プロジェクト"),
    ("Terminal {}", "ターミナル {}"),
    (
        "The connection to the daemon is lost",
        "デーモンとの接続が切れました",
    ),
    (
        "Could not start the program: {}",
        "プログラムを起動できません: {}",
    ),
    ("Clean up worktrees", "worktree の掃除"),
    ("Reading…", "読み込み中…"),
    ("Choose what the rules match", "ルールに合うものを選ぶ"),
    ("Remove {} chosen", "選んだ {} 件を削除"),
    ("Search in the files", "ファイル内を検索"),
    ("Searching…", "検索中…"),
    ("Nothing was found", "何も見つかりません"),
    ("Drafting…", "下書き中…"),
    ("Agents", "エージェント"),
    ("Limits", "利用上限"),
    ("Jump to a workspace or a tab", "ワークスペースやタブへ移動"),
    ("Open a file", "ファイルを開く"),
    ("Start an agent", "エージェントを起動"),
    ("Resume a session", "セッションを再開"),
    ("Create worktree “{}”", "worktree「{}」を作る"),
    (
        "Colors: dark, light, or as the desktop says",
        "配色: dark、light、デスクトップに合わせる",
    ),
    (
        "Save an edited file when the typing stops",
        "入力が止まったら編集中のファイルを保存する",
    ),
    (
        "Say on the desktop that an agent asks or is done",
        "エージェントの質問や完了をデスクトップに通知する",
    ),
    (
        "Do not sleep while an agent works",
        "エージェントの作業中はスリープしない",
    ),
    ("Find a setting", "設定を探す"),
    (
        "Edit the file (read at the next start)",
        "その他はファイルを編集(次の起動で反映)",
    ),
    ("set by the administrator", "管理者が設定"),
    ("Sort: as made", "並び: 作成順"),
    ("Sort: name", "並び: 名前"),
    ("Sort: status", "並び: 状態"),
    ("Name", "名前"),
    ("Comment", "コメント"),
    ("Status: {}", "状態: {}"),
    ("Unpin", "ピンを外す"),
    ("Pin", "ピン留め"),
    ("Unmute", "通知を戻す"),
    ("Mute", "通知を止める"),
    ("Save", "保存"),
    ("Message the agent", "エージェントへのメッセージ"),
    ("You", "あなた"),
    (
        "The agent asks for permission",
        "エージェントが許可を求めています",
    ),
    ("Allow", "許可"),
    ("Deny", "拒否"),
    ("Agent", "エージェント"),
    ("Nothing was said yet", "まだ会話はありません"),
    (
        "The agent asks for input: answer it in the terminal (Ctrl+Shift+M)",
        "エージェントが入力を待っています。ターミナルで答えてください (Ctrl+Shift+M)",
    ),
    (
        "Path of a repository or a folder",
        "リポジトリかフォルダのパス",
    ),
    (
        "Name of the work (: directories)",
        "作業の名前 (: ディレクトリ)",
    ),
    ("Filter workspaces", "ワークスペースを絞り込む"),
    ("Setup", "セットアップ"),
    ("Suspend environment", "環境を中断"),
    ("Resume environment", "環境を再開"),
    (
        "Close the terminals of the repository first",
        "先にこのリポジトリのターミナルを閉じてください",
    ),
    ("Filter", "絞り込み"),
    ("Filter: {}", "絞り込み: {}"),
    ("Clean up…", "掃除…"),
    ("Working…", "処理中…"),
    (
        "Remove anyway, losing what is not committed",
        "未コミットの変更を捨てて削除する",
    ),
    ("Run", "実行する"),
    ("Do not run", "実行しない"),
    ("Run and remove", "実行して削除"),
    ("Remove without running", "実行せずに削除"),
    ("Update {}", "{} を更新"),
    ("Install {}: {}", "{} をインストール: {}"),
    ("An agent", "エージェント"),
    (
        "Save or reload this file first",
        "先にこのファイルを保存か再読み込みしてください",
    ),
    (
        "Changed on disk since it was read: reload to see that, then save",
        "読み込んだ後にディスク上で変わっています。再読み込みして確認してから保存してください",
    ),
    ("Not saved: {}", "保存できません: {}"),
    ("Saved", "保存しました"),
    ("Saved and formatted", "保存して整形しました"),
    ("Saved; {}: {}", "保存しました。{}: {}"),
    ("Source", "ソース"),
    ("Preview", "プレビュー"),
    ("Blame", "Blame"),
    ("Reload", "再読み込み"),
    ("Open in $EDITOR", "$EDITOR で開く"),
    ("Remove for good?", "本当に削除する?"),
    ("Remove", "削除"),
    ("Open", "開く"),
    (
        "No skills. `orcxide skill add DIRECTORY` adds one.",
        "スキルはありません。`orcxide skill add DIRECTORY` で追加できます。",
    ),
    (
        "Choose a workspace of a repository first",
        "先にリポジトリのワークスペースを選んでください",
    ),
    ("Asking…", "問い合わせ中…"),
    ("Nothing is open", "開いているものはありません"),
    (
        "Add this repository to orcxide first",
        "先にこのリポジトリを orcxide に追加してください",
    ),
    ("Telling GitHub…", "GitHub に送信中…"),
    ("Done", "完了"),
    (
        "Show the tab of an agent first",
        "先にエージェントのタブを表示してください",
    ),
    ("The report cannot be written", "レポートを書き出せません"),
    ("Approve", "承認"),
    ("Approve now?", "承認する?"),
    ("Merge", "マージ"),
    ("Merge now?", "マージする?"),
    ("Auto-merge", "自動マージ"),
    ("Auto-merge now?", "自動マージする?"),
    ("Workspace", "ワークスペース"),
    ("Send feedback", "指摘を送る"),
    ("Claude Code, an agent", "エージェントの Claude Code"),
    ("Codex, an agent", "エージェントの Codex"),
    (
        "needed for repositories and worktrees",
        "リポジトリと worktree に必要",
    ),
    (
        "pull requests and issues of GitHub",
        "GitHub の pull request と issue",
    ),
    ("found", "あり"),
    ("not found", "なし"),
    (
        "Ctrl+Shift+T  a new terminal",
        "Ctrl+Shift+T  新しいターミナル",
    ),
    (
        "Ctrl+Shift+A  start or install an agent",
        "Ctrl+Shift+A  エージェントの起動・インストール",
    ),
    (
        "Ctrl+Shift+B  the repositories and worktrees",
        "Ctrl+Shift+B  リポジトリと worktree",
    ),
    (
        "Ctrl+Shift+K  jump to a workspace or tab",
        "Ctrl+Shift+K  ワークスペースやタブへ移動",
    ),
    ("Ctrl+,        settings", "Ctrl+,        設定"),
    ("Welcome to orcxide", "orcxide へようこそ"),
    ("Start", "はじめる"),
    ("Commit message", "コミットメッセージ"),
    ("New branch", "新しいブランチ"),
    ("Commit", "コミット"),
    ("Amend", "直前を修正"),
    ("Draft message", "メッセージを下書き"),
    ("Draft PR", "PR を下書き"),
    ("Pull", "Pull"),
    ("Push", "Push"),
    ("In conflict: {}", "競合中: {}"),
    ("Note on this line", "この行へのメモ"),
    (
        "Start an agent in this workspace first",
        "先にこのワークスペースでエージェントを起動してください",
    ),
    ("Send {} to the agent", "{} 件をエージェントに送る"),
    ("Uncommitted", "未コミット"),
    ("Branch", "ブランチ"),
    ("No changes", "変更はありません"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_passed_to_tr_has_a_translation() {
        let mut directories = vec![std::path::PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src"
        ))];
        let mut asked = 0;
        while let Some(directory) = directories.pop() {
            for entry in std::fs::read_dir(directory).expect("sources").flatten() {
                let path = entry.path();
                if path.is_dir() {
                    directories.push(path);
                    continue;
                }
                if path.ends_with("i18n.rs") {
                    continue;
                }
                let source = std::fs::read_to_string(&path).expect("source");
                // `tr("…")` and `trf("…"`, also when the text is on the next line.
                for call in ["tr(", "trf("] {
                    for (at, _) in source.match_indices(call) {
                        let before = source[..at].chars().next_back();
                        if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                            continue;
                        }
                        let Some(text) = source[at + call.len()..].trim_start().strip_prefix('"')
                        else {
                            continue;
                        };
                        let text = text.split('"').next().unwrap_or_default();
                        assert!(
                            JAPANESE.iter().any(|(english, _)| *english == text),
                            "{}: {text:?}",
                            path.display()
                        );
                        asked += 1;
                    }
                }
            }
        }
        assert!(asked > 60, "{asked}");
    }

    /// The literals of a source file that read as words for a person: two words of letters with a space.
    fn prose(source: &str) -> Vec<String> {
        let code = source.split("#[cfg(test)]").next().unwrap_or_default();
        let mut found = Vec::new();
        for line in code
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
        {
            // What is said by a failed expectation or on standard error is for whoever reads a log.
            if ["expect(", "eprintln!(", "assert"]
                .iter()
                .any(|call| line.contains(call))
            {
                continue;
            }
            let mut characters = line.chars();
            while let Some(c) = characters.next() {
                if c != '"' {
                    continue;
                }
                let mut text = String::new();
                while let Some(c) = characters.next() {
                    match c {
                        '"' => break,
                        '\\' => text.extend(
                            characters
                                .next()
                                .map(|escaped| ['\\', escaped])
                                .into_iter()
                                .flatten(),
                        ),
                        _ => text.push(c),
                    }
                }
                let word =
                    |word: &str| word.len() > 1 && word.chars().all(|c| c.is_ascii_alphabetic());
                let words: Vec<&str> = text.split(' ').collect();
                if words.windows(2).any(|pair| word(pair[0]) && word(pair[1])) {
                    found.push(text);
                }
            }
        }
        found
    }

    /// The window shows what these files say; the command line and the daemon stay English.
    #[test]
    fn what_the_window_says_has_a_translation() {
        const ELSEWHERE: [&str; 5] = ["cli", "i18n.rs", "mcp.rs", "daemon.rs", "main.rs"];
        let mut directories = vec![std::path::PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src"
        ))];
        let mut missing = Vec::new();
        while let Some(directory) = directories.pop() {
            for entry in std::fs::read_dir(directory).expect("sources").flatten() {
                let path = entry.path();
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or_default();
                if ELSEWHERE
                    .iter()
                    .any(|other| name == *other || name == format!("{other}.rs"))
                    || name == "tests.rs"
                {
                    continue;
                }
                if path.is_dir() {
                    directories.push(path);
                    continue;
                }
                for text in prose(&std::fs::read_to_string(&path).expect("source")) {
                    let known = JAPANESE.iter().any(|(english, _)| {
                        english.replace('\n', "\\n").replace('"', "\\\"") == text
                    });
                    if !known && !NOT_SHOWN.iter().any(|start| text.starts_with(start)) {
                        missing.push(format!("{name}: {text}"));
                    }
                }
            }
        }
        assert!(missing.is_empty(), "{}", missing.join("\n"));
    }

    /// Texts of those files that no person reads in the window: commands, queries and what is sent to a program.
    const NOT_SHOWN: &[&str] = &[
        // Sent to an agent or a program.
        "[Request interrupted",
        "Please address these notes",
        "Read {} and address",
        "What stands against",
        "this pull request",
        "\\n(Comments of people",
        "Write a git commit message",
        "Write a pull request title",
        "query($id",
        "git -C {}",
        "; code=$?",
        " hook exited",
        "--why=",
        "404 Not Found",
        // Names of fonts.
        "Noto Sans CJK",
        "Symbols Nerd Font",
        "Noto Color Emoji",
    ];

    #[test]
    fn the_language_of_the_system_is_taken_from_the_locale() {
        let of = |pairs: &'static [(&str, &str)]| {
            of_system(|name| {
                let found = pairs.iter().find(|(key, _)| *key == name);
                found.map(|(_, value)| (*value).to_owned())
            })
        };
        assert_eq!(of(&[("LANG", "ja_JP.UTF-8")]), Language::Japanese);
        assert_eq!(
            of(&[("LANG", "ja_JP.UTF-8"), ("LC_MESSAGES", "C.UTF-8")]),
            Language::English
        );
        assert_eq!(
            of(&[
                ("LANG", "en_US.UTF-8"),
                ("LC_ALL", ""),
                ("LC_MESSAGES", "ja")
            ]),
            Language::Japanese
        );
        assert_eq!(of(&[]), Language::English);
    }

    #[test]
    fn a_template_keeps_the_order_of_its_parts() {
        set_language(Language::Japanese);
        assert_eq!(trf("Install {}: {}", &["X", "y"]), "X をインストール: y");
        assert_eq!(tr("no translation"), "no translation");
        set_language(Language::English);
        assert_eq!(trf("Status: {}", &["done"]), "Status: done");
    }
}
