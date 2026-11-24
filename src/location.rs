use std::{env, fs::File, io::Read, path::Path, process::Command};

#[cfg(windows)]
pub const POWERSHELL_PROMPT: &str = r#"
$global:__ttyardOriginalPrompt = $function:prompt
function global:prompt {
    & $global:__ttyardOriginalPrompt
    $location = $ExecutionContext.SessionState.Path.CurrentFileSystemLocation
    [Console]::Write(('{0}]9;9;"{1}"{0}\' -f [char]27, $location.ProviderPath))
}
"#;

pub fn git_branch(cwd: &Path) -> Option<String> {
    let root = cwd.ancestors().find(|dir| dir.join(".git").exists())?;
    let git_dir = root.join(".git");
    let git_dir = if git_dir.is_dir() {
        git_dir
    } else {
        let pointer = read_metadata(&git_dir)?;
        root.join(pointer.trim_end_matches(['\r', '\n']).strip_prefix("gitdir: ")?)
    };
    let head = read_metadata(&git_dir.join("HEAD"))?;
    let branch = head.trim_end_matches(['\r', '\n']).strip_prefix("ref: refs/heads/")?;
    if branch == ".invalid" {
        // Reftable repositories keep the real HEAD in the ref store.
        branch_from_git(&git_dir)
    } else {
        (!branch.is_empty()).then(|| branch.replace(char::is_control, " "))
    }
}

fn read_metadata(path: &Path) -> Option<String> {
    const MAX_SIZE: u64 = 16 * 1024;
    if !path.is_file() {
        return None;
    }
    let mut contents = String::new();
    File::open(path).ok()?.take(MAX_SIZE).read_to_string(&mut contents).ok()?;
    ((contents.len() as u64) < MAX_SIZE).then_some(contents)
}

fn branch_from_git(git_dir: &Path) -> Option<String> {
    #[cfg(windows)]
    let executable = "git.exe";
    #[cfg(unix)]
    let executable = "git";
    let path = env::var_os("PATH")?;
    let program = env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(executable))
        .find(|path| path.is_file())?;
    let mut command = Command::new(program);
    command
        .arg("--git-dir")
        .arg(git_dir)
        .args(["symbolic-ref", "--quiet", "HEAD"])
        .env_remove("GIT_COMMON_DIR");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let reference = String::from_utf8_lossy(&output.stdout);
    let branch = reference.trim_end_matches(['\r', '\n']).strip_prefix("refs/heads/")?;
    (!branch.is_empty() && branch != ".invalid").then(|| branch.replace(char::is_control, " "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn reads_the_current_branch_from_subdirectories_and_worktrees() {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path().join("project");
        let head = repo.join(".git/HEAD");
        let subdir = repo.join("src");
        fs::create_dir_all(&subdir).unwrap();
        fs::create_dir_all(head.parent().unwrap()).unwrap();
        fs::write(&head, "ref: refs/heads/main\n").unwrap();
        assert_eq!(git_branch(&subdir).as_deref(), Some("main"));
        fs::write(&head, "ref: refs/heads/feature/sidebar\n").unwrap();
        assert_eq!(git_branch(&subdir).as_deref(), Some("feature/sidebar"));
        fs::write(&head, "1ad2fc371e4a33f464a62186164cdabad33da6e0\n").unwrap();
        assert_eq!(git_branch(&subdir), None);
        assert_eq!(git_branch(root.path()), None);

        let worktree = root.path().join("linked project");
        let worktree_git = repo.join(".git/worktrees/linked");
        fs::create_dir_all(&worktree).unwrap();
        fs::create_dir_all(&worktree_git).unwrap();
        fs::write(worktree.join(".git"), "gitdir: ../project/.git/worktrees/linked\r\n").unwrap();
        fs::write(worktree_git.join("HEAD"), "ref: refs/heads/linked-work\r\n").unwrap();
        assert_eq!(git_branch(&worktree).as_deref(), Some("linked-work"));
    }
}
