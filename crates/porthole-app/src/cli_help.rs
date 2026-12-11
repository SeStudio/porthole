//! Runtime localization of clap's help and errors. clap has no i18n, so the derive's command tree
//! is rewritten before parsing; only parse errors are rendered by hand. English stays the source of
//! truth (`--dump-help-catalog` prints the catalog); placeholders, `--json` output and the stripped
//! server build stay English.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::process::ExitCode;

use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{Arg, ArgAction, Command, CommandFactory, FromArgMatches};

use crate::Cli;
use crate::gui::config::Config;
use crate::gui::i18n::{self, Lang};

const ROOT: &str = "root";

/// Dotted command path to a flat, TOML-safe key segment. The root command is `root`; a subcommand
/// path joins its names with `_` (all subcommand names are plain lowercase, so this never collides).
fn path_seg(path: &[String]) -> String {
    if path.is_empty() {
        ROOT.to_string()
    } else {
        path.join("_")
    }
}

/// The catalog key for one argument's help. The auto `-h`/`-V` flags and every global flag are
/// keyed once (not per subcommand) so they are translated a single time.
fn arg_key(path: &[String], arg: &Arg) -> String {
    let id = arg.get_id().as_str();
    match id {
        "help" => "cli_help_flag_help".to_string(),
        "version" => "cli_help_flag_version".to_string(),
        _ if arg.is_global_set() => format!("cli_help_g_{id}"),
        _ => format!("cli_help_arg_{}_{id}", path_seg(path)),
    }
}

fn about_key(path: &[String]) -> String {
    format!("cli_help_about_{}", path_seg(path))
}

const STRUCTURAL: &[(&str, &str)] = &[
    ("cli_help_hdr_usage", "Usage"),
    ("cli_help_hdr_options", "Options"),
    ("cli_help_hdr_arguments", "Arguments"),
    ("cli_help_hdr_commands", "Commands"),
    ("cli_help_err_prefix", "error"),
    ("cli_help_try", "For more information, try '{arg}'."),
    ("cli_help_err_unknown_arg", "unexpected argument '{arg}' found"),
    ("cli_help_err_unknown_subcommand", "unrecognized subcommand '{name}'"),
    (
        "cli_help_err_missing_subcommand",
        "a required subcommand was not provided",
    ),
    (
        "cli_help_err_missing_required",
        "the following required arguments were not provided:",
    ),
    ("cli_help_err_invalid_value", "invalid value '{value}' for '{arg}'"),
    ("cli_help_err_possible", "possible values: {values}"),
    ("cli_help_err_tip_arg", "a similar argument exists: '{name}'"),
    (
        "cli_help_err_tip_subcommand",
        "a similar subcommand exists: '{name}'",
    ),
];

fn collect(cmd: &Command, path: &mut Vec<String>, out: &mut BTreeMap<String, String>) {
    if let Some(about) = cmd.get_about() {
        out.insert(about_key(path), about.to_string());
    }
    for arg in cmd.get_arguments() {
        if arg.is_hide_set() {
            continue;
        }
        if let Some(help) = arg.get_help() {
            out.entry(arg_key(path, arg)).or_insert_with(|| help.to_string());
        }
    }
    for sub in cmd.get_subcommands() {
        if sub.is_hide_set() {
            continue;
        }
        // clap adds a `help` subcommand to every command; key its about once, do not recurse.
        if sub.get_name() == "help" {
            if let Some(about) = sub.get_about() {
                out.insert("cli_help_about_helpcmd".to_string(), about.to_string());
            }
            continue;
        }
        path.push(sub.get_name().to_string());
        collect(sub, path, out);
        path.pop();
    }
}

fn catalog() -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (k, v) in STRUCTURAL {
        out.insert((*k).to_string(), (*v).to_string());
    }
    let mut cmd = Cli::command();
    // The auto help/version flags are only materialised once the command is built.
    cmd.build();
    let mut path = Vec::new();
    collect(&cmd, &mut path, &mut out);
    out
}

fn json_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\t' => o.push_str("\\t"),
            '\r' => o.push_str("\\r"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o
}

pub fn dump_catalog() {
    let cat = catalog();
    let mut out = String::from("{\n");
    let n = cat.len();
    for (i, (k, v)) in cat.iter().enumerate() {
        let comma = if i + 1 < n { "," } else { "" };
        out.push_str(&format!("  \"{}\": \"{}\"{}\n", json_escape(k), json_escape(v), comma));
    }
    out.push_str("}\n");
    print!("{out}");
}

/// clap's `Str` (used for help headings) only accepts `&'static str`, so intern the handful of
/// translated heading strings for the process. The CLI parses once and exits, and there are only a
/// few dozen headings, so the leak is bounded and never grows.
fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

fn help_template() -> String {
    format!(
        "{{before-help}}{{about-with-newline}}\n{usage}: {{usage}}\n\n{{all-args}}{{after-help}}",
        usage = i18n::tr_key("cli_help_hdr_usage"),
    )
}

fn localize(cmd: Command, path: Vec<String>) -> Command {
    let mut cmd = cmd;

    if let Some(about) = i18n::opt(&about_key(&path)) {
        cmd = cmd.about(about);
    }
    cmd = cmd
        .help_template(help_template())
        .subcommand_help_heading(leak(i18n::tr_key("cli_help_hdr_commands")));

    // Replace clap's auto -h/-V with our own so the arg loop below localizes their text and groups
    // them under the translated heading (clap's built-in ones would sit under an English "Options").
    cmd = cmd
        .disable_help_flag(true)
        .arg(Arg::new("help").short('h').long("help").action(ArgAction::Help));
    if path.is_empty() {
        cmd = cmd
            .disable_version_flag(true)
            .arg(Arg::new("version").short('V').long("version").action(ArgAction::Version));
    }

    let options_h = i18n::tr_key("cli_help_hdr_options");
    let arguments_h = i18n::tr_key("cli_help_hdr_arguments");

    // Collect ids first: mut_arg borrows the command mutably, so we cannot hold an argument
    // iterator across the calls.
    let args: Vec<(String, bool, Option<String>)> = cmd
        .get_arguments()
        .filter(|a| !a.is_hide_set())
        .map(|a| (a.get_id().as_str().to_string(), a.is_positional(), i18n::opt(&arg_key(&path, a))))
        .collect();
    for (id, positional, help) in args {
        let heading = leak(if positional { arguments_h.clone() } else { options_h.clone() });
        cmd = cmd.mut_arg(&id, move |a| {
            let a = a.help_heading(heading);
            match help {
                Some(h) => a.help(h),
                None => a,
            }
        });
    }

    let subs: Vec<String> = cmd
        .get_subcommands()
        .filter(|s| !s.is_hide_set())
        .map(|s| s.get_name().to_string())
        .collect();
    for name in subs {
        if name == "help" {
            cmd = cmd.mut_subcommand("help", |c| {
                let c = c
                    .help_template(help_template())
                    .subcommand_help_heading(leak(i18n::tr_key("cli_help_hdr_commands")));
                match i18n::opt("cli_help_about_helpcmd") {
                    Some(a) => c.about(a),
                    None => c,
                }
            });
            continue;
        }
        let mut child = path.clone();
        child.push(name.clone());
        cmd = cmd.mut_subcommand(&name, move |c| localize(c, child));
    }
    cmd
}

/// Read `--lang <v>` or `--lang=<v>` straight from argv. clap can't do this reliably here: when the
/// command line also carries `--help` or a bad value, a lenient pre-parse bails before it reaches
/// `--lang`, so the help/error would come out English. A raw scan always finds it.
fn flag_value(args: &[OsString], flag: &str) -> Option<String> {
    let eq = format!("{flag}=");
    let mut i = 0;
    while i < args.len() {
        if let Some(s) = args[i].to_str() {
            if s == flag {
                return args.get(i + 1).and_then(|v| v.to_str()).map(str::to_owned);
            }
            if let Some(rest) = s.strip_prefix(&eq) {
                return Some(rest.to_owned());
            }
        }
        i += 1;
    }
    None
}

/// The language for the CLI output, in order: `--lang`, the saved `language` setting, the system
/// locale (`LC_ALL`/`LC_MESSAGES`/`LANG`), else English. Read leniently so a malformed command line
/// still localizes its own error message.
fn resolve_language(args: &[OsString]) -> Lang {
    let from_env = || {
        ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty()))
            .and_then(|lc| Lang::from_locale(&lc))
    };
    flag_value(args, "--lang")
        .and_then(|s| Lang::parse(&s))
        .or_else(|| Config::load().language)
        .or_else(from_env)
        .unwrap_or(Lang::English)
}

fn render_error(e: clap::Error) -> ExitCode {
    let ctx_string = |k: ContextKind| match e.get(k) {
        Some(ContextValue::String(s)) => Some(s.clone()),
        _ => None,
    };
    let ctx_strings = |k: ContextKind| match e.get(k) {
        Some(ContextValue::Strings(v)) => Some(v.clone()),
        Some(ContextValue::String(s)) => Some(vec![s.clone()]),
        _ => None,
    };
    let tr = i18n::tr_key;
    let fill = |key: &str, from: &str, to: &str| tr(key).replace(from, to);

    let mut lines: Vec<String> = Vec::new();
    match e.kind() {
        ErrorKind::UnknownArgument => {
            let arg = ctx_string(ContextKind::InvalidArg).unwrap_or_default();
            lines.push(fill("cli_help_err_unknown_arg", "{arg}", &arg));
            if let Some(s) = ctx_string(ContextKind::SuggestedArg) {
                lines.push(format!("  {}", fill("cli_help_err_tip_arg", "{name}", &s)));
            }
        }
        ErrorKind::InvalidSubcommand => {
            let name = ctx_string(ContextKind::InvalidSubcommand).unwrap_or_default();
            lines.push(fill("cli_help_err_unknown_subcommand", "{name}", &name));
            if let Some(s) = ctx_string(ContextKind::SuggestedSubcommand) {
                lines.push(format!("  {}", fill("cli_help_err_tip_subcommand", "{name}", &s)));
            }
        }
        ErrorKind::MissingSubcommand => {
            lines.push(tr("cli_help_err_missing_subcommand"));
        }
        ErrorKind::MissingRequiredArgument => {
            lines.push(tr("cli_help_err_missing_required"));
            for a in ctx_strings(ContextKind::InvalidArg).unwrap_or_default() {
                lines.push(format!("  {a}"));
            }
        }
        ErrorKind::InvalidValue | ErrorKind::ValueValidation => {
            let arg = ctx_string(ContextKind::InvalidArg).unwrap_or_default();
            let value = ctx_string(ContextKind::InvalidValue).unwrap_or_default();
            lines.push(tr("cli_help_err_invalid_value").replace("{value}", &value).replace("{arg}", &arg));
            if let Some(valid) = ctx_strings(ContextKind::ValidValue) {
                lines.push(format!("  {}", fill("cli_help_err_possible", "{values}", &valid.join(", "))));
            }
        }
        // Help and version are not errors: print the (already localized) output and exit cleanly.
        ErrorKind::DisplayHelp
        | ErrorKind::DisplayVersion
        | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => {
            let _ = e.print();
            return ExitCode::SUCCESS;
        }
        // Anything we do not translate: clap's own message, so nothing is dropped.
        _ => {
            let _ = e.print();
            return ExitCode::from(2);
        }
    }

    let mut out = format!("{}: {}", tr("cli_help_err_prefix"), lines.join("\n"));
    if let Some(ContextValue::StyledStr(usage)) = e.get(ContextKind::Usage) {
        // clap prefixes the usage context with its own English "Usage:"; swap the word.
        let usage = usage.to_string().replacen("Usage:", &format!("{}:", tr("cli_help_hdr_usage")), 1);
        out.push_str("\n\n");
        out.push_str(&usage);
    }
    out.push_str("\n\n");
    out.push_str(&tr("cli_help_try").replace("{arg}", "--help"));
    eprintln!("{out}");
    ExitCode::from(2)
}

/// Parse the command line with localized help and errors. On an unknown flag it stays lenient
/// (old mods and Steam launch arguments must not block a run), exactly as the plain parser does;
/// on `--help`/`--version` or a real usage mistake it prints the localized text and exits.
pub fn parse_localized() -> Result<Cli, ExitCode> {
    let args: Vec<OsString> = std::env::args_os().collect();
    if let Some(path) = flag_value(&args, "--config") {
        Config::use_path(path.into());
    }
    i18n::set_active(resolve_language(&args));

    let cmd = localize(Cli::command(), Vec::new());
    match cmd.clone().try_get_matches_from(args.clone()) {
        Ok(m) => Ok(Cli::from_arg_matches(&m).expect("matches came from this command")),
        Err(e) if e.kind() == ErrorKind::UnknownArgument => {
            let (kept, _) = crate::drop_unknown_flags(&cmd, args);
            match cmd.try_get_matches_from(kept) {
                Ok(m) => Ok(Cli::from_arg_matches(&m).expect("matches came from this command")),
                Err(e) => Err(render_error(e)),
            }
        }
        Err(e) => Err(render_error(e)),
    }
}
