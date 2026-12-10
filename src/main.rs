mod acp;
mod app;
mod catalog;
mod chat;
mod cli;
mod config;
mod files;
mod registry;
mod rpc;
mod terminals;
mod ui;
mod update;
mod net;

use std::env::current_dir;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Error;
use clap::{Parser, Subcommand};
use tokio::runtime::Runtime;

use crate::app::Open;
use crate::cli::Printer;
use crate::config::Config;
use crate::registry::Launch;
use crate::ui::style::Theme;

#[derive(Parser)]
#[command(
    name = "cconnect-acp",
    version,
    about = "Agent Client Protocol in your terminal, with the look of Claude Code",
    args_conflicts_with_subcommands = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Action>,
    #[arg(help = "Open an agent by its id, installing it the first time")]
    agent: Option<String>,
    #[arg(
        short,
        long,
        value_name = "SESSION",
        num_args = 0..=1,
        default_missing_value = "",
        help = "Resume a session, or pick one when no id is given"
    )]
    resume: Option<String>,
    #[arg(short = 'C', long, value_name = "DIR", help = "Folder the agent works in")]
    cwd: Option<PathBuf>,
    #[arg(long, value_enum, help = "Colors for a dark or a light terminal")]
    theme: Option<Theme>,
    #[arg(long, help = "Use the whole screen, with the prompt pinned at the bottom")]
    fullscreen: bool,
    #[arg(long, conflicts_with = "fullscreen", help = "Keep the conversation in the terminal's own scrollback")]
    classic: bool,
    #[arg(last = true, value_name = "COMMAND", help = "Run any ACP agent command, without the registry")]
    run: Vec<String>,
}

#[derive(Subcommand)]
enum Action {
    #[command(about = "Update cconnect-acp to its latest version")]
    Update,
    #[command(about = "Manage the agents from the ACP registry")]
    Agent {
        #[command(subcommand)]
        action: AgentAction,
    },
}

#[derive(Subcommand)]
enum AgentAction {
    #[command(about = "Browse the ACP registry, or search it")]
    Search {
        #[arg(value_name = "text")]
        query: Vec<String>,
    },
    #[command(about = "Install agents from the registry")]
    Install {
        #[arg(required = true, value_name = "agent")]
        agents: Vec<String>,
    },
    #[command(about = "Update agents, or every installed one")]
    Update {
        #[arg(value_name = "agent")]
        agents: Vec<String>,
    },
    #[command(about = "Remove installed agents")]
    Remove {
        #[arg(required = true, value_name = "agent")]
        agents: Vec<String>,
    },
    #[command(about = "List the installed agents and their updates")]
    List,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let config = Config::load();
    let theme = cli.theme.unwrap_or_else(|| config.theme());
    let printer = Printer::new(theme);
    match cli.command {
        Some(Action::Update) => return cli::update_self(&printer),
        Some(Action::Agent { action }) => {
            return match action {
                AgentAction::Search { query } => cli::search(&printer, &query),
                AgentAction::Install { agents } => cli::install(&printer, &agents),
                AgentAction::Update { agents } => cli::update(&printer, &agents),
                AgentAction::Remove { agents } => cli::remove(&printer, &agents),
                AgentAction::List => cli::list(&printer),
            };
        }
        None => {}
    }
    let launch = match (cli.run.is_empty(), cli.agent) {
        (false, _) => Some(Launch::custom(cli.run)),
        (true, Some(id)) => match cli::ensure(&printer, &id) {
            Some(launch) => Some(launch),
            None => return ExitCode::FAILURE,
        },
        (true, None) => None,
    };
    let open = match cli.resume {
        Some(id) if id.is_empty() => Open::Pick,
        Some(id) => Open::Resume(id),
        None => Open::New,
    };
    let fullscreen = cli.fullscreen || (!cli.classic && config.fullscreen);
    let outcome = current_dir()
        .map(|folder| acp::absolute(cli.cwd.unwrap_or(folder)))
        .map_err(Error::from)
        .and_then(|cwd| Runtime::new()?.block_on(app::run(launch, open, cwd, theme, fullscreen, config.auto_updates)))
        .map(|()| ExitCode::SUCCESS);
    cli::result(&printer, outcome)
}
