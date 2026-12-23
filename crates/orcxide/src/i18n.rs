//! The text of the window in the language of the configuration. The English text is the key; what has no translation
//! is shown as it is.

use std::cell::Cell;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[default]
    #[serde(rename = "en")]
    English,
    #[serde(rename = "ja")]
    Japanese,
}

thread_local! {
    // The window is drawn on one thread; a test that chooses a language leaves the others alone.
    static CHOSEN: Cell<Language> = const { Cell::new(Language::English) };
}

pub fn set_language(language: Language) {
    CHOSEN.set(language);
}

/// `text` in the chosen language.
pub fn tr(text: &'static str) -> &'static str {
    match CHOSEN.get() {
        Language::English => text,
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
    (
        "The language of the window: en or ja",
        "画面の言語: en または ja",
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

    #[test]
    fn a_template_keeps_the_order_of_its_parts() {
        set_language(Language::Japanese);
        assert_eq!(trf("Install {}: {}", &["X", "y"]), "X をインストール: y");
        assert_eq!(tr("no translation"), "no translation");
        set_language(Language::English);
        assert_eq!(trf("Status: {}", &["done"]), "Status: done");
    }
}
