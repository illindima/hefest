//! Commands started in a terminal from here: running, testing and building projects.

/// What to do with a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum What {
    Run,
    Test,
    Build,
}

impl What {
    /// What to say when a folder has nothing for it.
    pub fn nothing(self) -> &'static str {
        match self {
            What::Run => "No project here can be run",
            What::Test => "No project here has tests",
            What::Build => "No project here can be built",
        }
    }

    /// What to ask when there are several.
    pub fn question(self) -> &'static str {
        match self {
            What::Run => "Run which project?",
            What::Test => "Test what?",
            What::Build => "Build which project?",
        }
    }
}

/// How long a program has to stop (ctrl+c) before the next command is typed: shells drop
/// what comes while they notice.
pub const STOPPING: std::time::Duration = std::time::Duration::from_millis(250);

/// How long a shell may take to start. Until then ctrl+c could end the shell itself, or it
/// could drop the command typed after it, so the terminal is started over instead.
pub const STARTING: std::time::Duration = std::time::Duration::from_secs(3);

/// Something to run in a terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    /// Nothing for a command from the palette.
    pub what: Option<What>,
    /// What it runs again in the same terminal as: the same program, or any test.
    pub slot: String,
    pub title: String,
    pub detail: String,
    pub command: String,
    /// Where it runs, if not in the main folder.
    pub folder: Option<std::path::PathBuf>,
}

/// The test at the cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestAt {
    /// With its namespace and the classes around it.
    pub class: String,
    /// The innermost class alone.
    pub short: String,
    pub test: Option<String>,
}
