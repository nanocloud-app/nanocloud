//! Talking to the person at the terminal: yes/no questions and aligned
//! summaries.

use std::io::{self, BufRead, IsTerminal, Write};

/// Exit code of a command whose question was answered "no" (or could not
/// be asked).
pub const CANCELLED: u8 = 4;

/// Asks a yes/no question. `default` is the answer to a bare Enter; `yes`
/// (`--yes`) answers yes without asking. Without a terminal to ask on, the
/// answer is no.
pub fn confirm(question: &str, default: bool, yes: bool) -> io::Result<bool> {
    let hint = if default { "[Y/n]" } else { "[y/N]" };
    if yes {
        println!("{question} {hint} yes (--yes)");
        return Ok(true);
    }
    if !io::stdin().is_terminal() {
        println!("{question} {hint} no (no terminal to ask on; pass --yes to answer yes)");
        return Ok(false);
    }
    print!("{question} {hint} ");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().lock().read_line(&mut answer)?;
    Ok(match answer.trim().to_ascii_lowercase().as_str() {
        "" => default,
        "y" | "yes" => true,
        _ => false,
    })
}

/// One line of an aligned summary: `Latest version  : 4.1.0`.
pub fn field(label: &str, value: &str) {
    println!("{label:<15} : {value}");
}
