// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A command as the program prints it, for a test that runs it.

/// The words of `command` as the shell gives them to a program, without their quotes: those of a
/// POSIX shell and those of Windows, whichever `everygraph_host::text::shell_word` writes on this
/// system.
///
/// # Panics
///
/// A quote that nothing closes.
#[must_use]
pub fn words(command: &str) -> Vec<String> {
    let (mut words, mut word) = (Vec::new(), None::<String>);
    let mut quote = None;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (None, ' ') => words.extend(word.take()),
            // `$'a\x09'` has a control character, as bash and zsh write it.
            (None, '$') if chars.next_if_eq(&'\'').is_some() => {
                let word = word.get_or_insert_default();
                while let Some(c) = chars.next_if(|&c| c != '\'') {
                    match (c, chars.peek()) {
                        ('\\', Some('x')) => {
                            let code: String = chars.by_ref().skip(1).take(2).collect();
                            word.push(u8::from_str_radix(&code, 16).expect("two digits").into());
                        }
                        ('\\', _) => word.extend(chars.next()),
                        _ => word.push(c),
                    }
                }
                assert!(chars.next().is_some(), "a quote is open: {command}");
            }
            (None, '\'' | '"') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            // `'\''` is a quote between two texts in quotes.
            (None, '\\') if chars.next_if_eq(&'\'').is_some() => {
                word.get_or_insert_default().push('\'');
            }
            // Twice is one, on Windows.
            (Some('"'), '"') if chars.next_if_eq(&'"').is_some() => {
                word.get_or_insert_default().push('"');
            }
            (Some(open), c) if c == open => quote = None,
            (_, c) => word.get_or_insert_default().push(c),
        }
    }
    assert!(quote.is_none(), "a quote is open: {command}");
    words.extend(word);
    words
}
