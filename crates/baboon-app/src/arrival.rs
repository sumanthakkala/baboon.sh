//! What a copy of the app that has just been downloaded may need before it works in full: a
//! place in the Applications folder, and git. Said in a banner over the main pages, each with
//! the button that settles it, and gone once it is settled.
//!
//! `places` is set only by the app itself: a test names its own.

use crate::controls::pill_button;
use crate::shell::{Act, Shell};
use crate::theme::pt;
use gpui::{div, prelude::*, AnyElement, Context, Div};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Apple's app that asks before it downloads the command line tools.
const GIT_INSTALLER: &str = "com.apple.dt.CommandLineTools.installondemand";

/// What puts git on a Debian or an Ubuntu.
const GIT_COMMAND: &str = "sudo apt install git";

#[derive(Clone, Debug, PartialEq)]
pub enum ArrivalAct {
    /// Copies the app into the Applications folder, then opens it there.
    MoveIn,
    /// Apple's own installer for the command line tools, git among them.
    InstallGit,
}

/// Where this copy is and where it could go: its bundle and the folders to try, best first.
#[derive(Clone, Debug, PartialEq)]
pub struct Places {
    pub bundle: PathBuf,
    pub folders: Vec<PathBuf>,
}

impl Places {
    /// For the running app: none when it is not in a bundle, or is where apps stay.
    pub fn of_this_app(home: &Path) -> Option<Places> {
        let bundle = baboon_core::update::bundle_of(&std::env::current_exe().ok()?)?;
        baboon_core::placement::unsettled(&bundle, home)
            .then(|| Places { bundle, folders: vec!["/Applications".into(), home.join("Applications")] })
    }
}

#[derive(Default)]
pub struct Arrival {
    pub places: Option<Places>,
    pub moving: bool,
    /// Where the app was moved to: it opens from there once this copy has quit.
    pub moved_to: Option<PathBuf>,
    pub problem: Option<String>,
    pub git_missing: bool,
    /// Looks for git. None in a test that does not say.
    pub git: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
}

impl Shell {
    pub fn arrival_act(&mut self, act: ArrivalAct, cx: &mut Context<Self>) {
        match act {
            ArrivalAct::MoveIn => {
                let Some(places) = self.arrival.places.clone().filter(|_| !self.arrival.moving) else { return };
                self.arrival.moving = true;
                self.arrival.problem = None;
                cx.spawn(async move |this, cx| {
                    let moved = cx
                        .background_executor()
                        .spawn(async move {
                            baboon_core::placement::move_in(&places.bundle, &places.folders, |old| {
                                let _ = baboon_core::update::trash(old);
                            })
                        })
                        .await;
                    let _ = this.update(cx, |shell: &mut Shell, cx| {
                        shell.arrival.moving = false;
                        match moved {
                            Ok(target) => {
                                shell.arrival.moved_to = Some(target);
                                shell.quit_act(crate::app_menu::QuitAct::Relaunch, cx);
                            }
                            Err(problem) => shell.arrival.problem = Some(problem),
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            // A distribution's own installer asks for a password, which is the user's to give.
            ArrivalAct::InstallGit if !cfg!(target_os = "macos") => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(GIT_COMMAND.into()));
            }
            ArrivalAct::InstallGit => {
                cx.background_executor()
                    .spawn(async {
                        let wait = std::time::Duration::from_secs(20);
                        let _ = baboon_core::shell::run("/usr/bin/xcode-select", &["--install"], None, wait);
                        // The installer opens behind this window, which looks like nothing happened.
                        // Until it has finished starting, macOS refuses to bring it forward.
                        for _ in 0..10 {
                            std::thread::sleep(std::time::Duration::from_millis(500));
                            if baboon_core::shell::run("/usr/bin/open", &["-b", GIT_INSTALLER], None, wait).is_ok_and(|opened| opened.ok())
                            {
                                break;
                            }
                        }
                    })
                    .detach();
            }
        }
        cx.notify();
    }

    /// Whether git is there, looked at with the clock until it is; then the pages are read again.
    pub fn look_for_git(&mut self, cx: &mut Context<Self>) {
        let Some(look) = self.arrival.git.clone() else { return };
        let missing = !look();
        if !missing {
            self.arrival.git = None;
            if self.arrival.git_missing {
                self.refresh_engine();
            }
        }
        if std::mem::replace(&mut self.arrival.git_missing, missing) != missing {
            cx.notify();
        }
    }
}

pub fn banners(shell: &Shell, cx: &mut Context<Shell>) -> Option<Div> {
    let palette = &shell.palette;
    let arrival = &shell.arrival;
    let mut said: Vec<AnyElement> = Vec::new();
    if arrival.places.is_some() {
        let detail = arrival.problem.clone().unwrap_or_else(|| {
            "This copy runs from the disk image or your Downloads folder. From there it cannot update itself, and agents lose the baboon command when the image is ejected.".into()
        });
        let label = if arrival.moving { "Moving…" } else { "Move and Reopen" };
        said.push(
            crate::pods::banner(
                palette,
                "folder",
                if arrival.problem.is_some() { palette.orange() } else { palette.accent },
                "Move Baboon.sh to your Applications folder".into(),
                detail,
                vec![pill_button(palette, "arrival-move", None, label, true)
                    .when(arrival.moving, |this| this.opacity(0.5))
                    .on_click(cx.listener(|this, _, window, cx| this.run(Act::Arrival(ArrivalAct::MoveIn), window, cx)))
                    .into_any_element()],
            )
            .into_any_element(),
        );
    }
    if arrival.git_missing {
        said.push(
            crate::pods::banner(
                palette,
                "warning",
                palette.orange(),
                format!("Git is not installed on this {}", baboon_core::platform::MACHINE),
                if cfg!(target_os = "macos") {
                    "Pods are git worktrees, so they need it. Apple's command line tools include it; this goes away by itself once they are installed.".to_string()
                } else {
                    format!("Pods are git worktrees, so they need it. In a terminal: {GIT_COMMAND}. This goes away by itself once it is installed.")
                },
                vec![pill_button(palette, "arrival-git", None, if cfg!(target_os = "macos") { "Install…" } else { "Copy Command" }, true)
                    .on_click(cx.listener(|this, _, window, cx| this.run(Act::Arrival(ArrivalAct::InstallGit), window, cx)))
                    .into_any_element()],
            )
            .into_any_element(),
        );
    }
    (!said.is_empty()).then(|| div().flex().flex_col().flex_none().gap(pt(10.0)).px(pt(20.0)).pt(pt(14.0)).children(said))
}
