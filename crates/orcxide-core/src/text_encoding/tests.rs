use super::*;

const JAPANESE: &str = "これは日本語の文章です。\n文字コードを調べます。\n改行も残します。\n";

fn bytes(text: &str, encoding: &str) -> Vec<u8> {
    encode_part(text, encoding).expect("held")
}

fn read(bytes: &[u8]) -> (String, Form) {
    decode(bytes, Reading::default()).expect("text")
}

#[test]
fn japanese_is_guessed_and_written_back_as_it_was() {
    for encoding in ["shiftjis", "eucjp"] {
        let held = bytes(JAPANESE, encoding);
        let (text, form) = read(&held);
        assert_eq!((text.as_str(), form.encoding), (JAPANESE, encoding));
        assert_eq!(encode(&text, &form, "\n").expect("held"), held);
        // A changed line is written in the same encoding.
        let changed = text.replace("調べます", "確かめます");
        assert_eq!(
            encode(&changed, &form, "\n").expect("held"),
            bytes(&changed, encoding)
        );
    }
}

#[test]
fn every_encoding_keeps_its_bytes() {
    for &(encoding, _) in ENCODINGS {
        let held = bytes("plain\r\ntext", encoding);
        let (text, form) = decode_as(&held, encoding).expect(encoding);
        assert_eq!(text, "plain\ntext", "{encoding}");
        assert_eq!(
            encode(&text, &form, "\n").expect(encoding),
            held,
            "{encoding}"
        );
        assert_eq!(
            encode("plain\nnew\ntext", &form, "\n").expect(encoding),
            bytes("plain\r\nnew\r\ntext", encoding),
            "{encoding}"
        );
    }
}

#[test]
fn a_character_that_is_not_held_stops_the_save() {
    let (_, form) = read(&bytes(JAPANESE, "shiftjis"));
    let lost = encode("これは\n😀\n", &form, "\n");
    assert_eq!(
        lost,
        Err(Unmappable {
            character: '😀',
            line: 2
        })
    );
}

#[test]
fn what_is_not_changed_keeps_its_bytes_though_it_has_two_spellings() {
    // 0xED40 and 0xFA5C are both the same character in Shift_JIS; only one of them is written by the encoder.
    let held = [bytes("あ\n", "shiftjis"), vec![0xed, 0x40, b'\n']].concat();
    let (text, form) = decode_as(&held, "shiftjis").expect("text");
    let changed = text.replacen('あ', "い", 1);
    let written = encode(&changed, &form, "\n").expect("held");
    assert!(written.ends_with(&[0xed, 0x40, b'\n']), "{written:?}");
}

#[test]
fn line_ends_and_the_last_one_are_kept() {
    let (text, form) = read(b"a\r\nb\nc");
    assert_eq!(encode(&text, &form, "\n").expect("held"), b"a\r\nb\nc");
    assert_eq!(
        encode("a\nB\nc\nd", &form, "\n").expect("held"),
        b"a\r\nB\nc\nd"
    );
    assert_eq!(
        encode("a\nb\nc\n", &form, "\n").expect("held"),
        b"a\r\nb\nc\n"
    );
    assert_eq!(encode("a\nb", &form, "\n").expect("held"), b"a\r\nb");
    // A file without a line end takes the chosen one.
    let (_, one) = read(b"one");
    assert_eq!(
        encode("one\ntwo", &one, "\r\n").expect("held"),
        b"one\r\ntwo"
    );
}

#[test]
fn marks_and_utf16_are_kept_and_binary_is_not_text() {
    let marked = b"\xef\xbb\xbfhello\n";
    let (text, form) = read(marked);
    assert_eq!((text.as_str(), form.bom), ("hello\n", true));
    assert_eq!(encode(&text, &form, "\n").expect("held"), marked);
    let wide = [vec![0xff, 0xfe], bytes("日本\r\n語\r\n", "utf16le")].concat();
    let (text, form) = read(&wide);
    assert_eq!((text.as_str(), form.encoding), ("日本\n語\n", "utf16le"));
    assert_eq!(encode(&text, &form, "\n").expect("held"), wide);
    assert_eq!(decode(b"\x89PNG\0\0\xff", Reading::default()), None);
    // With guessing off, only what is chosen is read.
    let japanese = bytes(JAPANESE, "shiftjis");
    let off = Reading {
        encoding: "utf8",
        guess: false,
    };
    assert_eq!(decode(&japanese, off), None);
    let chosen = Reading {
        encoding: "shiftjis",
        guess: false,
    };
    assert_eq!(decode(&japanese, chosen).expect("text").0, JAPANESE);
}

#[test]
fn a_final_newline_is_added_only_where_there_is_text_without_one() {
    assert_eq!(with_final_newline("a").as_deref(), Some("a\n"));
    assert_eq!(with_final_newline("a\n"), None);
    assert_eq!(with_final_newline(""), None);
    assert_eq!(with_final_newline("\u{feff}"), None);
}

#[test]
fn the_code_pages_of_dos_and_koi8_hold_each_of_their_bytes() {
    for encoding in [
        "cp437", "cp850", "cp852", "cp857", "cp865", "cp1125", "koi8ru", "koi8t",
    ] {
        for byte in 0x80..=0xffu8 {
            let held = [b'a', byte, b'\r', b'\n', b'b'];
            let Some((text, form)) = decode_as(&held, encoding) else {
                continue;
            };
            assert_eq!(
                encode(&text, &form, "\n").expect(encoding),
                held,
                "{encoding} {byte:#x}"
            );
            // And where the line is changed around it.
            let changed = text.replacen('a', "c", 1);
            let written = encode(&changed, &form, "\n").expect(encoding);
            assert_eq!(written[1], byte, "{encoding} {byte:#x}");
        }
    }
    assert_eq!(decode_as(&[0x80, 0x87], "cp437").expect("read").0, "Çç");
    assert_eq!(decode_as(&[0xa6, 0xae], "koi8ru").expect("read").0, "іў");
    // A byte that a code page has no character for is not of it.
    assert_eq!(decode_as(&[0x88], "koi8t"), None);
}

#[test]
fn an_encoding_is_guessed_from_around_the_first_letter_that_is_not_ascii() {
    let held = [
        "plain line\n".repeat(2000).into_bytes(),
        bytes(&JAPANESE.repeat(20), "shiftjis"),
    ]
    .concat();
    let (_, form) = read(&held);
    assert_eq!(form.encoding, "shiftjis");
    assert_eq!(encode(&read(&held).0, &form, "\n").expect("held"), held);
}

#[test]
fn utf16_without_a_mark_is_read_when_it_is_the_chosen_encoding() {
    let chosen = Reading {
        encoding: "utf16le",
        guess: true,
    };
    let held = bytes("plain words\r\n日本\r\n", "utf16le");
    let (text, form) = decode(&held, chosen).expect("text");
    assert_eq!((text.as_str(), form.bom), ("plain words\n日本\n", false));
    assert_eq!(encode(&text, &form, "\n").expect("held"), held);
    // A text of UTF-8 and a binary file are not taken for it.
    assert_eq!(decode(b"words\n", chosen).expect("text").1.encoding, "utf8");
    assert_eq!(decode(b"\x89PNG\0\0\x01\x02", chosen), None);
}
