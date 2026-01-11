use std::fs;
use std::path::{Path, PathBuf};
use chrono::{DateTime, Local};
use colored::*;
use clap::Parser;
use sysinfo::Disks;
use std::collections::{HashMap, HashSet}; // Aggiunto HashSet
use std::io::{self, Write, stdin, Read};
use termion::event::Key;
use termion::input::TermRead;
use termion::raw::IntoRawMode;
use unicode_width::UnicodeWidthStr;
// Per gestire gli Inode su sistemi Unix (FreeBSD/Linux)
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;

#[derive(Parser, Debug)]
#[command(name = "dir", no_binary_name = true)]
struct Cli {
    #[arg(default_value = ".")]
    pattern: String,
    #[arg(short = 'd', long)]
    directory: Option<String>,
    #[arg(short = 'p', long)]
    pause: bool,
    #[arg(short = 'b', long)]
    bare: bool,
    #[arg(short = 'a', long)]
    all: bool,
    #[arg(short = 's', long)]
    subdirectories: bool,
    #[arg(long)]
    os: bool,
    #[arg(long)]
    od: bool,
    #[arg(long)]
    stat: bool,
    #[arg(long)]
    space: bool,
}

struct ScanResult {
    file_count: u64,
    dir_count: u64,
    total_size: u64,
    line_count: u32,
    ext_map: HashMap<String, (u64, u64)>,
    visited_inodes: HashSet<u64>, // Tracciamento per non contare due volte gli hard link
}

fn format_number(n: u64) -> String {
    let s = n.to_string();
    let mut result = String::new();
    let chars: Vec<char> = s.chars().rev().collect();
    for (i, c) in chars.iter().enumerate() {
        if i > 0 && i % 3 == 0 { result.push('.'); }
        result.push(*c);
    }
    result.chars().rev().collect()
}

fn wait_for_keypress() {
    print!("Premere un tasto per continuare...");
    io::stdout().flush().unwrap();
    let _ = stdin().read(&mut [0u8]).unwrap();
}

fn get_color_for_name(name: &str, is_dir: bool) -> ColoredString {
    if is_dir { return name.blue().bold(); }
    let lower = name.to_lowercase();
    if lower.ends_with(".exe") || lower.ends_with(".sh") { name.green().bold() }
    else if lower.ends_with(".zip") || lower.ends_with(".tar") { name.red().bold() }
    else { name.white() }
}

// Versione corretta che ignora hard link duplicati
fn get_dir_size_recursive(path: &Path, visited: &mut HashSet<u64>) -> u64 {
    let mut size = 0;
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.filter_map(Result::ok) {
            if let Ok(md) = fs::symlink_metadata(entry.path()) {
                if md.is_dir() {
                    size += get_dir_size_recursive(&entry.path(), visited);
                } else {
                    #[cfg(unix)]
                    {
                        let inode = md.ino();
                        if visited.insert(inode) {
                            size += md.len();
                        }
                    }
                    #[cfg(not(unix))]
                    {
                        size += md.len();
                    }
                }
            }
        }
    }
    size
}

// Helper per inizializzare il set di inode
fn get_dir_size(path: &Path) -> u64 {
    let mut visited = HashSet::new();
    get_dir_size_recursive(path, &mut visited)
}

fn scan_and_print(dir_path: &Path, cli: &Cli, stats: &mut ScanResult) {
    if !cli.bare {
        println!("\n Directory of {}\n", dir_path.display().to_string().yellow());
        stats.line_count += 3;
    }
    let mut entries_data: Vec<(PathBuf, fs::Metadata)> = Vec::new();

    if let Ok(entries) = fs::read_dir(dir_path) {
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if let Ok(md) = fs::symlink_metadata(&path) {
                let name = path.file_name().unwrap().to_string_lossy();
                if !cli.all && name.starts_with('.') { continue; }
                entries_data.push((path, md));
            }
        }

        if cli.os { entries_data.sort_by(|a, b| b.1.len().cmp(&a.1.len())); }
        else if cli.od { entries_data.sort_by(|a, b| b.1.modified().unwrap().cmp(&a.1.modified().unwrap())); }
        else { entries_data.sort_by_key(|e| e.0.file_name().unwrap().to_ascii_lowercase()); }

        for (path, md) in &entries_data {
            if cli.pause && stats.line_count >= 20 {
                wait_for_keypress();
                stats.line_count = 0;
            }

            let name = path.file_name().unwrap().to_string_lossy().to_string();
            let is_dir = md.is_dir();
            
            if is_dir { 
                stats.dir_count += 1; 
            } else {
                stats.file_count += 1;
                
                // Logica Anti-Duplicazione Hard Link
                let mut current_file_size = md.len();
                #[cfg(unix)]
                {
                    if !stats.visited_inodes.insert(md.ino()) {
                        current_file_size = 0; // Già contato, spazio reale occupato 0
                    }
                }

                stats.total_size += current_file_size;
                let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_else(|| "no ext".into());
                let e = stats.ext_map.entry(ext).or_insert((0, 0));
                e.0 += 1; 
                e.1 += current_file_size;
            }

            let dt: DateTime<Local> = md.modified().unwrap_or_else(|_| std::time::SystemTime::now()).into();
            let name_col = get_color_for_name(&name, is_dir);

            if !cli.bare {
                println!("{}  {:<14} {}",
                    dt.format("%m/%d/%Y  %I:%M %p"),
                    if is_dir { "<DIR>".blue().bold() } else { format_number(md.len()).white().into() },
                    name_col
                );
                stats.line_count += 1;
            } else {
                println!("{}", name);
                stats.line_count += 1;
            }
        }

        if cli.subdirectories {
            for (path, md) in &entries_data {
                if md.is_dir() { scan_and_print(path, cli, stats); }
            }
        }
    }
}

fn run_treesize(start_path: PathBuf) {
    let mut current_path = fs::canonicalize(&start_path).unwrap_or(start_path);
    let mut stdout = io::stdout().into_raw_mode().unwrap();
    let mut stdin_keys = stdin().keys();
    let mut cursor_idx = 0;

    loop {
        let mut items: Vec<(String, u64, bool)> = Vec::new();
        if let Ok(entries) = fs::read_dir(&current_path) {
            for entry in entries.filter_map(Result::ok) {
                let path = entry.path();
                let name = path.file_name().unwrap().to_string_lossy().to_string();
                let size = if path.is_dir() { get_dir_size(&path) } else { entry.metadata().map(|m| m.len()).unwrap_or(0) };
                items.push((name, size, path.is_dir()));
            }
        }
        items.sort_by(|a, b| b.1.cmp(&a.1));

        if cursor_idx >= items.len() { cursor_idx = items.len().saturating_sub(1); }

        write!(stdout, "{}{}", termion::clear::All, termion::cursor::Goto(1, 1)).unwrap();

        write!(stdout, "{}{}", termion::cursor::Goto(1, 1), "=".repeat(110).cyan()).unwrap();
        write!(stdout, "{} PATH: {}", termion::cursor::Goto(1, 2), current_path.display().to_string().bold().yellow()).unwrap();
        write!(stdout, "{} COMANDI: [↑/↓] Naviga | [INVIO] Entra | [B] Indietro | [Q] Esci", termion::cursor::Goto(1, 3)).unwrap();
        write!(stdout, "{}{}", termion::cursor::Goto(1, 4), "=".repeat(110).cyan()).unwrap();

        write!(stdout, "{}Nome", termion::cursor::Goto(2, 5)).unwrap();
        write!(stdout, "{}Dimensione (Bytes)", termion::cursor::Goto(50, 5)).unwrap();
        write!(stdout, "{}Occupazione", termion::cursor::Goto(80, 5)).unwrap();
        write!(stdout, "{}{}", termion::cursor::Goto(1, 6), "-".repeat(110)).unwrap();

        let max_size = items.get(0).map(|x| x.1).unwrap_or(1);

        let start_row = 7;
        for (i, (name, size, is_dir)) in items.iter().enumerate().take(25) {
            let row = (start_row + i) as u16;
            let type_icon = if *is_dir { "[DIR] " } else { "      " };

            let mut short_name = name.clone();
            if short_name.len() > 35 { short_name.truncate(32); short_name.push_str("..."); }
            let full_name = format!("{}{}", type_icon, short_name);

            let size_str = format_number(*size);
            let bar_len = ((*size as f64 / max_size as f64) * 20.0) as usize;
            let bar = "■".repeat(bar_len);

            if i == cursor_idx {
                write!(stdout, "{}{}", termion::cursor::Goto(1, row), " ".repeat(110).on_white()).unwrap();
                write!(stdout, "{}{}", termion::cursor::Goto(2, row), full_name.black().on_white().bold()).unwrap();
                write!(stdout, "{}{}", termion::cursor::Goto(50, row), size_str.black().on_white().bold()).unwrap();
                write!(stdout, "{}{}", termion::cursor::Goto(80, row), bar.black().on_white().bold()).unwrap();
            } else {
                let name_col = if *is_dir { full_name.blue().bold() } else { full_name.white() };
                write!(stdout, "{}{}", termion::cursor::Goto(2, row), name_col).unwrap();
                write!(stdout, "{}{}", termion::cursor::Goto(50, row), size_str.green()).unwrap();
                write!(stdout, "{}{}", termion::cursor::Goto(80, row), bar.red()).unwrap();
            }
        }

        stdout.flush().unwrap();

        if let Some(Ok(key)) = stdin_keys.next() {
            match key {
                Key::Char('q') => break,
                Key::Char('b') => {
                    if let Some(p) = current_path.parent() {
                        current_path = p.to_path_buf();
                        cursor_idx = 0;
                    }
                },
                Key::Up => cursor_idx = cursor_idx.saturating_sub(1),
                Key::Down => if cursor_idx < items.len() - 1 { cursor_idx += 1 },
                Key::Char('\n') => {
                    if let Some(item) = items.get(cursor_idx) {
                        if item.2 {
                            let new_path = current_path.join(&item.0);
                            if let Ok(canonical) = fs::canonicalize(new_path) {
                                current_path = canonical;
                                cursor_idx = 0;
                            }
                        }
                    }
                },
                _ => {}
            }
        }
    }
}

fn main() {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();

    if raw_args.iter().any(|arg| arg == "/help" || arg == "/?") {
        println!("DIR Ultra - Comandi:");
        println!("  /p      Pausa ogni 20 righe");
        println!("  /space  TreeSize Interattivo");
        println!("  /s      Ricerca ricorsiva");
        println!("  /os     Ordina per dimensione");
        println!("  /od     Ordina per data");
        return;
    }

    let mut processed = Vec::new();
    let mut i = 0;
    while i < raw_args.len() {
        let arg = &raw_args[i];
        if arg.starts_with('/') && arg.len() > 1 {
            let flag = arg[1..].to_lowercase();
            match flag.as_str() {
                "space" => processed.push("--space".to_string()),
                "os"    => processed.push("--os".to_string()),
                "od"    => processed.push("--od".to_string()),
                "p"     => processed.push("--pause".to_string()),
                "s"     => processed.push("--subdirectories".to_string()),
                "d"     => if i + 1 < raw_args.len() {
                    processed.push("-d".into());
                    processed.push(raw_args[i+1].clone());
                    i += 1;
                },
                _ => processed.push(format!("-{}", flag)),
            }
        } else { processed.push(arg.clone()); }
        i += 1;
    }

    let cli = Cli::parse_from(&processed);
    let start_path = PathBuf::from(cli.directory.as_ref().unwrap_or(&cli.pattern));

    if cli.space {
        run_treesize(start_path);
    } else {
        let mut stats = ScanResult { 
            file_count: 0, 
            dir_count: 0, 
            total_size: 0, 
            line_count: 0, 
            ext_map: HashMap::new(),
            visited_inodes: HashSet::new() 
        };
        let disks = Disks::new_with_refreshed_list();
        let abs_p = fs::canonicalize(&start_path).unwrap_or(start_path.clone());

        if let Some(d) = disks.iter().find(|d| abs_p.starts_with(d.mount_point())) {
            println!("\n Volume in drive is {} ({})", d.file_system().to_string_lossy().yellow().bold(), d.mount_point().display());
        }

        scan_and_print(&start_path, &cli, &mut stats);

        let free_space = disks.iter().find(|d| abs_p.starts_with(d.mount_point())).map(|d| d.available_space()).unwrap_or(0);
        println!("\n{:>15} File(s) {:>15} bytes", stats.file_count, format_number(stats.total_size));
        println!("{:>15} Dir(s)  {:>15} bytes liberi", stats.dir_count, format_number(free_space));
    }
}
