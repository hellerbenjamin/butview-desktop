//! Answers one JSON request per line, to try the desktop interface in a browser:
//! `cargo run --example ask -- <repository>`

use std::io::BufRead;

use butview_desktop::reader::Reader;

fn main() {
    // Only kept where asked, so trying things out never touches real marks.
    let mut reader = Reader::new(std::env::var_os("BUTVIEW_STATE").map(Into::into));
    if let Some(path) = std::env::args().nth(1)
        && let Err(error) = reader.open(path.as_ref())
    {
        eprintln!("{error}");
    }
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let answer = serde_json::from_str(&line)
            .map_err(|e| e.to_string())
            .and_then(|request| reader.answer(request));
        match answer {
            Ok(value) => println!("{}", serde_json::json!({ "ok": value })),
            Err(error) => println!("{}", serde_json::json!({ "error": error })),
        }
    }
}
