//! Window closing does not own the lifetime of a VPN or service.
//! Keep the decision independent of the three UI entry points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Intent {
    Caption,
    NativeClose,
    Quit,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Park,
    CancelCheck,
    Wait,
    Review,
    Quit,
}
#[derive(Default, Clone, Copy)]
pub(crate) struct State {
    pub checking_servers: bool,
    pub changing: bool,
    pub reviewing: bool,
    pub active: bool,
    pub armed: bool,
}
impl State {
    pub fn decide(self, source: Intent) -> Step {
        if source != Intent::Caption && self.checking_servers {
            Step::CancelCheck
        } else if source != Intent::Quit {
            Step::Park
        } else if self.changing || self.reviewing {
            Step::Wait
        } else if self.active || self.armed {
            Step::Review
        } else {
            Step::Quit
        }
    }
    /// Only the result of the accepted request can complete a pending exit.
    /// The engine publishes its post-stop VPN and guard state before this acknowledgement.
    pub fn reviewed(
        self,
        requested: bool,
        success: bool,
        keep: bool,
        observed: Option<bool>,
    ) -> bool {
        requested
            && success
            && !self.active
            && !self.changing
            && !self.checking_servers
            && observed == Some(keep)
            && self.armed == keep
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn closing_a_window_never_bypasses_the_exit_decision() {
        for mask in 0..32 {
            let state = State {
                checking_servers: mask & 1 != 0,
                changing: mask & 2 != 0,
                reviewing: mask & 4 != 0,
                active: mask & 8 != 0,
                armed: mask & 16 != 0,
            };
            assert_eq!(state.decide(Intent::Caption), Step::Park);
            assert_eq!(
                state.decide(Intent::NativeClose),
                if state.checking_servers {
                    Step::CancelCheck
                } else {
                    Step::Park
                }
            );
            assert_eq!(
                state.decide(Intent::Quit),
                match mask {
                    n if n & 1 != 0 => Step::CancelCheck,
                    n if n & 6 != 0 => Step::Wait,
                    0 => Step::Quit,
                    _ => Step::Review,
                }
            );
        }
    }
    #[test]
    fn quit_requires_the_requested_guard_result_and_a_completed_stop() {
        for keep in [false, true] {
            let clean = State {
                armed: keep,
                reviewing: true,
                ..Default::default()
            };
            assert!(clean.reviewed(true, true, keep, Some(keep)));
            assert!(!clean.reviewed(false, true, keep, Some(keep)));
            assert!(!clean.reviewed(true, false, keep, Some(keep)));
            assert!(!clean.reviewed(true, true, keep, None));
            assert!(!clean.reviewed(true, true, keep, Some(!keep)));
            for blocked in [
                State {
                    active: true,
                    ..clean
                },
                State {
                    changing: true,
                    ..clean
                },
                State {
                    checking_servers: true,
                    ..clean
                },
                State {
                    armed: !keep,
                    ..clean
                },
            ] {
                assert!(!blocked.reviewed(true, true, keep, Some(keep)));
            }
        }
    }
}
