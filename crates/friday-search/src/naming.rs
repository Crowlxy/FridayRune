//! 命名手段からエイリアス列への変換。ADR-0011 の「役割を選ぶだけで、セル表に行を足さない」を守る場所。
//!
//! 名前の決め方は項目の種別によらず 1 か所に集める。新しい命名手段は `Sources` の項目を
//! 1 つ増やして `aliases` に 1 行足すだけで済み、`Role` を増やすことにはならない。
//! `Role` を増やしたくなったら、その命名手段のモデル化を間違えている。

use crate::relevance::{Alias, Looseness, Role, normalize};

/// 供給元が自分の項目について知っている名前のすべて。
#[derive(Debug, Clone, Default)]
pub struct Sources {
    /// 表示名
    pub name: String,
    /// 表示名と同じ強さで項目を指すもの（スタートメニューでの改名、Command のキーワード）
    pub strong_names: Vec<String>,
    /// 同じ名前の別の言い方（ローカライズ名、exe のバージョン情報、利用者が書いた読み）
    pub translations: Vec<String>,
    /// 何が提供したか（Extension 名、共有フォルダの登録名）
    pub owner_name: Option<String>,
    /// 識別子（Store アプリの AppUserModelID など）
    pub identifier: Option<String>,
    /// 実行ファイル名（`excel.exe`）
    pub executable_name: Option<String>,
    /// 利用者が `settings.json` に書いた別名
    pub user_aliases: Vec<String>,
    /// 表示名の頭文字（`Visual Studio Code` → `vsc`）でも引けるようにするか。
    /// 名前を人が付けた項目（アプリ・Command・Quicklink）だけに使う。ファイル名に付けると、
    /// 空白を含む名前のファイルが短い語をすべて奪う
    pub initials: bool,
}

impl Sources {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Default::default()
        }
    }
}

/// この項目が持つ命名手段のすべてを、役割付きの平坦なエイリアス列へ落とす。
pub fn aliases(sources: &Sources) -> Vec<Alias> {
    let mut seen: Vec<String> = Vec::new();
    let mut out: Vec<Alias> = Vec::new();

    let push = |out: &mut Vec<Alias>, seen: &mut Vec<String>, alias: Alias| {
        if alias.text.is_empty() {
            return;
        }
        if seen.iter().any(|s| s.as_str() == &*alias.text) {
            return;
        }
        seen.push(alias.text.to_string());
        out.push(alias);
    };

    // 利用者の別名が最初。意図的なので、他と重複したら他を落とす
    for text in &sources.user_aliases {
        if let Some(text) = usable(text) {
            push(&mut out, &mut seen, Alias::user_alias(text));
        }
    }

    if let Some(name) = usable(&sources.name) {
        push(&mut out, &mut seen, Alias::name(name));
    }
    for text in &sources.strong_names {
        if let Some(text) = usable(text) {
            push(&mut out, &mut seen, Alias::name(text));
        }
    }
    for text in &sources.translations {
        if let Some(text) = usable(text) {
            push(&mut out, &mut seen, Alias::translation(text));
        }
    }

    // 読み。名前と強い別名と訳語のすべてから起こす
    let readable: Vec<&String> = std::iter::once(&sources.name)
        .chain(sources.strong_names.iter())
        .chain(sources.translations.iter())
        .collect();
    for text in readable {
        for form in typed_forms(text) {
            push(&mut out, &mut seen, Alias::translation(&form));
        }
    }

    // 頭文字は打ち切ったときだけ表示名と同じ強さにする。前置一致を許すと、2 文字の語が
    // 頭文字の揃った項目すべてに当たり、名前の前方一致（`vscode.ico`）より上に来てしまう
    if sources.initials
        && let Some(text) = initials(&sources.name)
    {
        push(
            &mut out,
            &mut seen,
            Alias::with_looseness(&text, Role::Name, Looseness::Exact),
        );
    }

    if let Some(owner) = sources.owner_name.as_ref().and_then(|o| usable(o)) {
        push(&mut out, &mut seen, Alias::owner(owner));
    }

    if let Some(identifier) = sources.identifier.as_ref().and_then(|i| usable(i)) {
        push(
            &mut out,
            &mut seen,
            Alias::technical(&identifying_part(identifier)),
        );
        // 識別子の全体は完全一致のみ。前置一致を許すと "com" があらゆる項目に当たる
        push(
            &mut out,
            &mut seen,
            Alias::with_looseness(identifier, Role::Technical, Looseness::Exact),
        );
    }

    if let Some(exe) = sources.executable_name.as_ref().and_then(|e| usable(e))
        && !exe.eq_ignore_ascii_case(&sources.name)
    {
        push(&mut out, &mut seen, Alias::technical(exe));
        // 拡張子を落とした形も引けるようにする（`excel.exe` → `excel`）
        if let Some(stem) = exe.rsplit_once('.').map(|(stem, _)| stem) {
            push(&mut out, &mut seen, Alias::technical(stem));
        }
    }

    out
}

/// 頭文字の最小の長さ。2 文字の頭文字は語として短すぎ、ほかの項目の前方一致を押しのける。
pub const MIN_INITIALS: usize = 3;

/// 表示名の各語の頭文字を並べたもの。語は英数字の連なりで、括弧や記号は区切りとして扱う。
/// 頭文字が英数字でない語（かな・漢字）を含む名前と、語が `MIN_INITIALS` に満たない名前は None。
pub fn initials(name: &str) -> Option<String> {
    let mut out = String::new();
    for word in name.split(|c: char| !c.is_alphanumeric()) {
        let Some(first) = word.chars().next() else {
            continue;
        };
        if !first.is_ascii_alphanumeric() {
            return None;
        }
        out.push(first.to_ascii_lowercase());
    }
    (out.len() >= MIN_INITIALS).then_some(out)
}

/// 使える名前か。空白のみ、プレースホルダは捨てる。
pub(crate) fn usable(raw: &str) -> Option<&str> {
    let text = raw.trim();
    if text.is_empty() || is_placeholder(text) {
        return None;
    }
    Some(text)
}

/// 翻訳されずに残ったプレースホルダ。`SOME_APP_NAME` のような 1 語は名前ではない。
fn is_placeholder(name: &str) -> bool {
    name.contains('_') && !name.chars().any(|c| c.is_lowercase() || c.is_whitespace())
}

/// 識別子から先頭の逆 DNS 成分を落とす。ほぼすべての項目に共通する前置になるため。
/// Store アプリの AppUserModelID（`Family_PublisherHash!EntryPoint`）は
/// ファミリー名だけを残す。
pub fn identifying_part(identifier: &str) -> String {
    // `!EntryPoint` を落とす
    let head = identifier.split('!').next().unwrap_or(identifier);
    // `_PublisherHash` を落とす
    let head = head.rsplit_once('_').map_or(head, |(family, _)| family);
    // 先頭の逆 DNS 成分を落とす
    match head.split_once('.') {
        Some((_, rest)) if !rest.is_empty() => rest.to_owned(),
        _ => head.to_owned(),
    }
}

/// かな・カナを含む名前から、打ちうるローマ字形を起こす。
/// 漢字の読みは起こさない（辞書が要り、インデックス容量と起動時間の予算に効くため。ADR-0011）。
/// かなを含まない名前は空を返す。
pub fn typed_forms(name: &str) -> Vec<String> {
    let folded = normalize(name);
    if !folded.chars().any(is_hiragana) {
        return Vec::new();
    }
    let hepburn = romanize(&folded, Style::Hepburn);
    let kunrei = romanize(&folded, Style::Kunrei);
    let mut out = Vec::with_capacity(2);
    if hepburn != folded && !hepburn.is_empty() {
        out.push(hepburn.clone());
    }
    if kunrei != hepburn && kunrei != folded && !kunrei.is_empty() {
        out.push(kunrei);
    }
    out
}

fn is_hiragana(c: char) -> bool {
    ('\u{3041}'..='\u{3096}').contains(&c)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    /// ヘボン式: し=shi、つ=tsu、じゃ=ja
    Hepburn,
    /// 訓令式: し=si、つ=tu、じゃ=zya
    Kunrei,
}

/// ひらがなをローマ字へ写す。かな以外の文字はそのまま通す。
fn romanize(folded: &str, style: Style) -> String {
    let chars: Vec<char> = folded.chars().collect();
    let mut out = String::with_capacity(folded.len() * 2);
    let mut i = 0usize;

    while i < chars.len() {
        let c = chars[i];

        // 促音: 次の音の子音を重ねる
        if c == 'っ' {
            if let Some(next) = chars.get(i + 1) {
                let next_roman = syllable(*next, chars.get(i + 2).copied(), style);
                if let Some((roman, _)) = next_roman
                    && let Some(first) = roman.chars().next()
                    && first != 'a'
                    && first != 'i'
                    && first != 'u'
                    && first != 'e'
                    && first != 'o'
                {
                    out.push(first);
                }
            }
            i += 1;
            continue;
        }

        // 長音符は落とす（打ち方が揺れるため、伸ばさない形に寄せる）
        if c == 'ー' {
            i += 1;
            continue;
        }

        match syllable(c, chars.get(i + 1).copied(), style) {
            Some((roman, consumed)) => {
                out.push_str(&roman);
                i += consumed;
            }
            None => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// 1 音（拗音なら 2 文字）をローマ字にする。戻り値は (ローマ字, 消費した文字数)。
fn syllable(c: char, next: Option<char>, style: Style) -> Option<(String, usize)> {
    // 拗音: 「い」段 + 小さい や/ゆ/よ
    if let Some(small) = next
        && matches!(small, 'ゃ' | 'ゅ' | 'ょ')
        && let Some(stem) = palatal_stem(c, style)
    {
        let vowel = match small {
            'ゃ' => 'a',
            'ゅ' => 'u',
            _ => 'o',
        };
        // sh / ch / j は「y」を挟まない（sha, cho, ja）
        let roman = if stem.ends_with("sh") || stem.ends_with("ch") || stem == "j" {
            format!("{stem}{vowel}")
        } else {
            format!("{stem}y{vowel}")
        };
        return Some((roman, 2));
    }
    basic(c, style).map(|r| (r.to_owned(), 1))
}

/// 拗音の語幹。「い」段の字だけが持つ。
fn palatal_stem(c: char, style: Style) -> Option<&'static str> {
    Some(match (c, style) {
        ('き', _) => "k",
        ('ぎ', _) => "g",
        ('し', Style::Hepburn) => "sh",
        ('し', Style::Kunrei) => "s",
        ('じ', Style::Hepburn) => "j",
        ('じ', Style::Kunrei) => "z",
        ('ち', Style::Hepburn) => "ch",
        ('ち', Style::Kunrei) => "t",
        ('ぢ', Style::Hepburn) => "j",
        ('ぢ', Style::Kunrei) => "d",
        ('に', _) => "n",
        ('ひ', _) => "h",
        ('び', _) => "b",
        ('ぴ', _) => "p",
        ('み', _) => "m",
        ('り', _) => "r",
        _ => return None,
    })
}

/// 単独のかな 1 文字。
fn basic(c: char, style: Style) -> Option<&'static str> {
    let hepburn = style == Style::Hepburn;
    Some(match c {
        'あ' | 'ぁ' => "a",
        'い' | 'ぃ' => "i",
        'う' | 'ぅ' => "u",
        'え' | 'ぇ' => "e",
        'お' | 'ぉ' => "o",
        'か' | 'ゕ' => "ka",
        'き' => "ki",
        'く' => "ku",
        'け' | 'ゖ' => "ke",
        'こ' => "ko",
        'が' => "ga",
        'ぎ' => "gi",
        'ぐ' => "gu",
        'げ' => "ge",
        'ご' => "go",
        'さ' => "sa",
        'し' => {
            if hepburn {
                "shi"
            } else {
                "si"
            }
        }
        'す' => "su",
        'せ' => "se",
        'そ' => "so",
        'ざ' => "za",
        'じ' => {
            if hepburn {
                "ji"
            } else {
                "zi"
            }
        }
        'ず' => "zu",
        'ぜ' => "ze",
        'ぞ' => "zo",
        'た' => "ta",
        'ち' => {
            if hepburn {
                "chi"
            } else {
                "ti"
            }
        }
        'つ' => {
            if hepburn {
                "tsu"
            } else {
                "tu"
            }
        }
        'て' => "te",
        'と' => "to",
        'だ' => "da",
        'ぢ' => {
            if hepburn {
                "ji"
            } else {
                "di"
            }
        }
        'づ' => {
            if hepburn {
                "zu"
            } else {
                "du"
            }
        }
        'で' => "de",
        'ど' => "do",
        'な' => "na",
        'に' => "ni",
        'ぬ' => "nu",
        'ね' => "ne",
        'の' => "no",
        'は' => "ha",
        'ひ' => "hi",
        'ふ' => {
            if hepburn {
                "fu"
            } else {
                "hu"
            }
        }
        'へ' => "he",
        'ほ' => "ho",
        'ば' => "ba",
        'び' => "bi",
        'ぶ' => "bu",
        'べ' => "be",
        'ぼ' => "bo",
        'ぱ' => "pa",
        'ぴ' => "pi",
        'ぷ' => "pu",
        'ぺ' => "pe",
        'ぽ' => "po",
        'ま' => "ma",
        'み' => "mi",
        'む' => "mu",
        'め' => "me",
        'も' => "mo",
        'や' | 'ゃ' => "ya",
        'ゆ' | 'ゅ' => "yu",
        'よ' | 'ょ' => "yo",
        'ら' => "ra",
        'り' => "ri",
        'る' => "ru",
        'れ' => "re",
        'ろ' => "ro",
        'わ' | 'ゎ' => "wa",
        'ゐ' => "i",
        'ゑ' => "e",
        'を' => "o",
        'ん' => "n",
        'ゔ' => "vu",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relevance::{
        POOL_TOP, PROTECTION_FLOOR, Query, Tier, match_normalized, quality_of as quality,
    };

    #[test]
    fn romanization_covers_hepburn_and_kunrei() {
        let forms = typed_forms("せいさん");
        assert!(forms.contains(&"seisan".to_string()), "{forms:?}");

        let forms = typed_forms("しゅっか");
        assert!(forms.contains(&"shukka".to_string()), "{forms:?}");
        assert!(forms.contains(&"syukka".to_string()), "{forms:?}");

        let forms = typed_forms("つうち");
        assert!(forms.contains(&"tsuuchi".to_string()), "{forms:?}");
        assert!(forms.contains(&"tuuti".to_string()), "{forms:?}");
    }

    #[test]
    fn romanization_reads_katakana_through_normalization() {
        let forms = typed_forms("セイサン");
        assert!(forms.contains(&"seisan".to_string()), "{forms:?}");
    }

    #[test]
    fn romanization_drops_the_long_vowel_mark() {
        let forms = typed_forms("コーヒー");
        assert!(forms.contains(&"kohi".to_string()), "{forms:?}");
    }

    #[test]
    fn names_without_kana_produce_no_reading() {
        assert!(typed_forms("Excel").is_empty());
        assert!(typed_forms("生産計画").is_empty(), "漢字の読みは起こさない");
    }

    #[test]
    fn mixed_names_romanize_only_their_kana() {
        let forms = typed_forms("生産けいかく");
        assert!(
            forms.iter().any(|f| f.contains("keikaku")),
            "かなの部分は読める: {forms:?}"
        );
    }

    #[test]
    fn identifying_part_strips_store_noise() {
        assert_eq!(
            identifying_part("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"),
            "WindowsCalculator"
        );
        assert_eq!(
            identifying_part("com.squirrel.Slack.slack"),
            "squirrel.Slack.slack"
        );
        assert_eq!(identifying_part("Notepad"), "Notepad");
    }

    #[test]
    fn placeholders_are_dropped() {
        let sources = Sources {
            name: "Excel".into(),
            translations: vec!["SOME_APP_NAME".into(), "エクセル".into()],
            ..Default::default()
        };
        let list = aliases(&sources);
        assert!(list.iter().all(|a| &*a.text != "some_app_name"));
        assert!(list.iter().any(|a| &*a.text == "えくせる"));
    }

    #[test]
    fn aliases_are_deduplicated_and_keep_the_strongest_role() {
        let sources = Sources {
            name: "Excel".into(),
            user_aliases: vec!["Excel".into()],
            executable_name: Some("EXCEL.EXE".into()),
            ..Default::default()
        };
        let list = aliases(&sources);
        let excel: Vec<&Alias> = list.iter().filter(|a| &*a.text == "excel").collect();
        assert_eq!(excel.len(), 1, "重複しない: {list:?}");
        assert_eq!(excel[0].role, Role::UserAlias, "強い役割が残る");
    }

    #[test]
    fn identifier_is_exact_only_as_a_whole() {
        let sources = Sources {
            name: "電卓".into(),
            identifier: Some("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".into()),
            ..Default::default()
        };
        let list = aliases(&sources);
        let whole = list
            .iter()
            .find(|a| a.text.contains("8wekyb3d8bbwe"))
            .expect("識別子の全体がある");
        assert_eq!(whole.looseness, Looseness::Exact);

        // 全体は前置一致では引けない
        let q = Query::new("microsoft");
        let m = match_normalized(&q, &whole.text).expect("前置としては当たる");
        assert_eq!(m.tier, Tier::Prefix);
        assert!(!whole.looseness.accepts(m.tier), "しかし受け入れない");
    }

    #[test]
    fn a_japanese_app_is_found_by_romaji() {
        let sources = Sources {
            name: "でんたく".into(),
            ..Default::default()
        };
        let list = aliases(&sources);
        assert!(
            quality(&Query::new("dentaku"), &list).is_some(),
            "ローマ字で引ける: {list:?}"
        );
        assert!(quality(&Query::new("でんたく"), &list).is_some());
    }

    #[test]
    fn initials_take_the_first_letter_of_each_word() {
        assert_eq!(initials("Visual Studio Code").as_deref(), Some("vsc"));
        assert_eq!(
            initials("Microsoft Teams (work or school)").as_deref(),
            Some("mtwos")
        );
        assert_eq!(initials("Microsoft 365 Copilot").as_deref(), Some("m3c"));
        assert_eq!(initials("Google Chrome"), None, "2 文字は短すぎる");
        assert_eq!(initials("Excel"), None);
        assert_eq!(initials("Visual 計算 Code"), None, "英数字でない語を含む");
    }

    #[test]
    fn initials_count_only_when_typed_in_full() {
        let sources = Sources {
            name: "Visual Studio Code".into(),
            initials: true,
            ..Default::default()
        };
        let list = aliases(&sources);
        let full = quality(&Query::new("vsc"), &list).expect("頭文字で引ける");
        assert!(
            full >= PROTECTION_FLOOR,
            "打ち切れば表示名の完全一致と同じ強さ"
        );
        let part = quality(&Query::new("vs"), &list).unwrap_or(0);
        assert!(part < POOL_TOP, "途中までは頭文字として扱わない: {part}");

        let off = aliases(&Sources::new("Visual Studio Code"));
        assert!(quality(&Query::new("vsc"), &off).unwrap_or(0) < POOL_TOP);
    }
}
