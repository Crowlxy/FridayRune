//! AI Actions (C# `Friday.Core.Ai.AiActions`, ADR-0081): the seven operations on selected or
//! clipboard-history text, the instruction put before the text, the 32,000-unit limit and the
//! shortened text shown before sending. No I/O.

/// C# `AiActionKind`, in the on-screen order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AiActionKind {
    Summarize,
    Proofread,
    Polite,
    Translate,
    Explain,
    Reply,
    Ask,
}

/// Where the text came from (C# `AiActionEntry`): only a selection can be replaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiActionEntry {
    Selection,
    ClipboardHistory,
}

impl AiActionEntry {
    /// C# `AiActions.CanReplaceSelection`.
    pub fn can_replace_selection(self) -> bool {
        self == Self::Selection
    }
}

/// C# `AiActions.All`: kind and on-screen name.
pub const ALL: [(AiActionKind, &str); 7] = [
    (AiActionKind::Summarize, "要約"),
    (AiActionKind::Proofread, "校正"),
    (AiActionKind::Polite, "丁寧な文章へ書き換え"),
    (AiActionKind::Translate, "翻訳"),
    (AiActionKind::Explain, "説明"),
    (AiActionKind::Reply, "メールの返信を作る"),
    (AiActionKind::Ask, "自由に聞く"),
];

/// C# `AiPolicy.MaximumPromptCharacters` (UTF-16 code units, like C# `string.Length`).
pub const MAX_PROMPT_UNITS: usize = 32_000;

/// C# `AiPolicy.FailureText(AiFailure.TooLong)`.
pub const TOO_LONG: &str = "送る文は 32,000 文字までにしてください";

/// On-screen name of `kind`.
pub fn name(kind: AiActionKind) -> &'static str {
    ALL.iter()
        .find(|(k, _)| *k == kind)
        .map_or("", |(_, name)| name)
}

/// Length as C# counts it (UTF-16 code units).
pub fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// C# `AiActions.BuildPrompt`: the instruction, then the text with its spaces and line breaks.
pub fn build_prompt(kind: AiActionKind, text: &str, question: &str) -> String {
    let instruction = match kind {
        AiActionKind::Summarize => "次の文を日本語で簡潔に要約してください。".to_owned(),
        AiActionKind::Proofread => "次の文の誤字、脱字、文法を校正してください。意味を変えず、校正後の文だけを返してください。".to_owned(),
        AiActionKind::Polite => "次の文を、意味を変えず丁寧で自然な文章へ書き換えてください。書き換えた文だけを返してください。".to_owned(),
        AiActionKind::Translate => "次の文が日本語なら英語へ、それ以外の言語なら日本語へ翻訳してください。翻訳した文だけを返してください。".to_owned(),
        AiActionKind::Explain => "次の文の内容を日本語で分かりやすく説明してください。".to_owned(),
        AiActionKind::Reply => "次のメールに対する丁寧な返信の案を日本語で作ってください。文にない事実や約束は作らず、返信の文だけを返してください。".to_owned(),
        AiActionKind::Ask => format!(
            "次の文について、以下の質問に答えてください。\n\n[質問]\n{}",
            question.trim()
        ),
    };
    format!("{instruction}\n\n[対象の文]\n{text}")
}

/// C# `AiActions.TryBuildPrompt`: checks the text, the Ask question and the limit (instruction
/// included). The error is the text C# shows.
pub fn try_build_prompt(kind: AiActionKind, text: &str, question: &str) -> Result<String, String> {
    if text.trim().is_empty() {
        return Err("対象の文がありません".to_owned());
    }
    if kind == AiActionKind::Ask && question.trim().is_empty() {
        return Err("質問を入力してください".to_owned());
    }
    let prompt = build_prompt(kind, text, question);
    if utf16_len(&prompt) > MAX_PROMPT_UNITS {
        return Err(TOO_LONG.to_owned());
    }
    Ok(prompt)
}

/// C# `AiActions.ConfirmationPreview`: a long prompt keeps its first and last `edge` UTF-16
/// units around 「（中略）」, never splitting a surrogate pair.
pub fn confirmation_preview(prompt: &str, edge: usize) -> String {
    let edge = edge.max(1);
    let units: Vec<u16> = prompt.encode_utf16().collect();
    if units.len() <= edge * 2 {
        return prompt.to_owned();
    }
    let is_high = |u: u16| (0xD800..0xDC00).contains(&u);
    let is_low = |u: u16| (0xDC00..0xE000).contains(&u);
    let mut head = edge;
    let mut tail = units.len() - edge;
    if is_high(units[head - 1]) && is_low(units[head]) {
        head -= 1;
    }
    if is_low(units[tail]) && is_high(units[tail - 1]) {
        tail += 1;
    }
    format!(
        "{}\n\n（中略）\n\n{}",
        String::from_utf16_lossy(&units[..head]),
        String::from_utf16_lossy(&units[tail..])
    )
}

/// Edge length C# passes to [`confirmation_preview`].
pub const PREVIEW_EDGE: usize = 600;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts_put_the_instruction_first_and_keep_the_text() {
        let p = build_prompt(AiActionKind::Proofread, "  あ\nい ", "");
        assert_eq!(
            p,
            "次の文の誤字、脱字、文法を校正してください。意味を変えず、校正後の文だけを返してください。\n\n[対象の文]\n  あ\nい "
        );
        let ask = build_prompt(AiActionKind::Ask, "本文", "  これは何？ ");
        assert_eq!(
            ask,
            "次の文について、以下の質問に答えてください。\n\n[質問]\nこれは何？\n\n[対象の文]\n本文"
        );
        assert_eq!(ALL.len(), 7);
        assert_eq!(name(AiActionKind::Reply), "メールの返信を作る");
    }

    #[test]
    fn checks_text_question_and_the_limit_in_utf16_units() {
        assert_eq!(
            try_build_prompt(AiActionKind::Summarize, " \n", ""),
            Err("対象の文がありません".to_owned())
        );
        assert_eq!(
            try_build_prompt(AiActionKind::Ask, "本文", " "),
            Err("質問を入力してください".to_owned())
        );
        let overhead = utf16_len(&build_prompt(AiActionKind::Summarize, "", ""));
        let fits = "a".repeat(MAX_PROMPT_UNITS - overhead);
        assert!(try_build_prompt(AiActionKind::Summarize, &fits, "").is_ok());
        // An emoji is two UTF-16 units: the same number of chars no longer fits.
        let emoji = format!("{}😀", "a".repeat(MAX_PROMPT_UNITS - overhead - 1));
        assert_eq!(
            try_build_prompt(AiActionKind::Summarize, &emoji, ""),
            Err(TOO_LONG.to_owned())
        );
    }

    #[test]
    fn preview_keeps_both_edges_without_splitting_surrogates() {
        assert_eq!(confirmation_preview("短い", 600), "短い");
        let long = format!("{}{}", "a".repeat(700), "b".repeat(700));
        let preview = confirmation_preview(&long, 600);
        assert!(preview.starts_with(&"a".repeat(600)));
        assert!(preview.ends_with(&"b".repeat(600)));
        assert!(preview.contains("\n\n（中略）\n\n"));
        // 599 units, then an emoji across the head boundary; the tail edge splits another one.
        let tricky = format!(
            "{}😀{}😀{}",
            "a".repeat(599),
            "x".repeat(300),
            "c".repeat(599)
        );
        let preview = confirmation_preview(&tricky, 600);
        let (head, tail) = preview.split_once("\n\n（中略）\n\n").unwrap();
        assert_eq!(head, "a".repeat(599));
        assert_eq!(tail, "c".repeat(599));
    }
}
