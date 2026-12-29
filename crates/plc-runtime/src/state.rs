//! The state of the PLC and every way it can change.
//!
//! Nothing here allocates or blocks: the scan uses it.

use std::fmt;

use crate::fault::Fault;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// The bus starts. No scan runs.
    Starting,
    Stop,
    Run,
    Fault,
}

impl State {
    pub const ALL: [State; 4] = [State::Starting, State::Stop, State::Run, State::Fault];

    pub const fn as_str(self) -> &'static str {
        match self {
            State::Starting => "STARTING",
            State::Stop => "STOP",
            State::Run => "RUN",
            State::Fault => "FAULT",
        }
    }
}

impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What can happen. The first three are commands.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Start,
    Stop,
    Reset,
    BusStarted,
    BusDidNotStart,
    /// The program stopped with an error. The scan goes on.
    ProgramFault,
    /// The scan ended by itself, so the bus is stopped too.
    ScanEnded,
    /// It is time for the next attempt to start the bus.
    RetryIsDue,
}

impl Event {
    pub const ALL: [Event; 8] = [
        Event::Start,
        Event::Stop,
        Event::Reset,
        Event::BusStarted,
        Event::BusDidNotStart,
        Event::ProgramFault,
        Event::ScanEnded,
        Event::RetryIsDue,
    ];
}

/// Where a transition leads.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum To {
    State(State),
    /// RUN or STOP: what was asked for, or what it was before the fault.
    Next,
    /// The state stays, but STOP comes next.
    NextIsStop,
    /// The state and the fault stay, and the outputs of `[safe_outputs]` go off too.
    OutputsOff,
}

/// When a transition is possible.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum When {
    Always,
    ScanRuns,
    BusIsStopped,
    /// The bus is stopped, and the PLC will start it again by itself.
    RetryIsPlanned,
}

/// Every transition. The same table is in `docs/design/phase-1.md`. What isn't here is refused.
pub const TRANSITIONS: &[(State, Event, When, To)] = {
    use self::{Event as E, State as S, To::*, When::*};
    &[
        (S::Starting, E::Stop, Always, NextIsStop),
        (S::Starting, E::BusStarted, Always, Next),
        (S::Starting, E::BusDidNotStart, Always, State(S::Fault)),
        (S::Stop, E::Start, Always, State(S::Run)),
        (S::Stop, E::ScanEnded, Always, State(S::Fault)),
        (S::Run, E::Stop, Always, State(S::Stop)),
        (S::Run, E::ProgramFault, Always, State(S::Fault)),
        (S::Run, E::ScanEnded, Always, State(S::Fault)),
        (S::Fault, E::Reset, ScanRuns, State(S::Stop)),
        (S::Fault, E::Reset, BusIsStopped, State(S::Starting)),
        (S::Fault, E::RetryIsDue, RetryIsPlanned, State(S::Starting)),
        (S::Fault, E::Stop, RetryIsPlanned, NextIsStop),
        (S::Fault, E::Stop, Always, OutputsOff),
        (S::Fault, E::ScanEnded, ScanRuns, State(S::Fault)),
    ]
};

#[derive(Copy, Clone, Debug)]
pub struct Machine {
    state: State,
    /// STOP or RUN: the state after the next start of the bus.
    next: State,
    /// The first one, or the reason why the last start of the bus failed.
    fault: Option<Fault>,
    scan_runs: bool,
    retry_is_planned: bool,
    /// Somebody gave a stop in FAULT.
    outputs_are_off: bool,
    /// `after_bus_fault = "restart"` in the project.
    retries: bool,
    /// `--require-rt` blocked entering RUN after real-time setup failed.
    run_forbidden: bool,
}

impl Machine {
    /// `next` is STOP or RUN.
    pub fn new(next: State, retries: bool) -> Self {
        Self {
            state: State::Starting,
            next,
            fault: None,
            scan_runs: false,
            retry_is_planned: false,
            outputs_are_off: false,
            retries,
            run_forbidden: false,
        }
    }

    /// Prevents entering RUN (for `--require-rt` when real-time setup failed).
    pub fn forbid_run(&mut self) {
        self.run_forbidden = true;
        self.next = State::Stop;
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn fault(&self) -> Option<Fault> {
        self.fault
    }

    /// False when the bus is stopped or starts.
    pub fn scan_runs(&self) -> bool {
        self.scan_runs
    }

    pub fn retry_is_planned(&self) -> bool {
        self.retry_is_planned
    }

    /// Whether the outputs have the values of `[safe_outputs]`: after a program error, as long as
    /// the bus runs and nobody gives a stop. In every other case they are off.
    pub fn has_safe_outputs(&self) -> bool {
        self.state == State::Fault && self.scan_runs && !self.outputs_are_off
    }

    /// STOP or RUN when the PLC goes there by itself, otherwise `None`.
    pub fn next(&self) -> Option<State> {
        (self.state == State::Starting || self.retry_is_planned).then_some(self.next)
    }

    fn holds(&self, when: When) -> bool {
        match when {
            When::Always => true,
            When::ScanRuns => self.scan_runs,
            When::BusIsStopped => !self.scan_runs,
            When::RetryIsPlanned => self.retry_is_planned,
        }
    }

    /// False when the table doesn't allow it. Then nothing has changed.
    pub fn handle(&mut self, event: Event) -> bool {
        self.apply(event, None)
    }

    /// For the events that are a fault.
    pub fn fail(&mut self, event: Event, fault: Fault) -> bool {
        self.apply(event, Some(fault))
    }

    fn apply(&mut self, event: Event, fault: Option<Fault>) -> bool {
        if self.run_forbidden && event == Event::Start {
            return false;
        }
        let row = TRANSITIONS
            .iter()
            .find(|(from, on, when, _)| *from == self.state && *on == event && self.holds(*when));
        let Some((from, _, _, to)) = row else {
            return false;
        };
        match event {
            Event::ScanEnded => {
                let is_bus_fault = fault.is_some_and(|f| f.cause.is_bus_fault());
                // After a program error a person has to look, whatever the bus does.
                self.retry_is_planned = self.retries && is_bus_fault && *from != State::Fault;
                self.next = if *from == State::Run && self.retry_is_planned {
                    State::Run
                } else {
                    State::Stop
                };
                self.scan_runs = false;
            }
            Event::BusDidNotStart => {
                self.retry_is_planned = self.retries;
                if !self.retries {
                    self.next = State::Stop;
                }
            }
            Event::BusStarted => self.scan_runs = true,
            _ => {}
        }
        match to {
            To::State(state) => self.state = *state,
            To::Next => self.state = self.next,
            To::NextIsStop => self.next = State::Stop,
            To::OutputsOff => self.outputs_are_off = true,
        }
        if self.state == State::Fault {
            if let Some(fault) = fault {
                self.fault.get_or_insert(fault);
            }
        } else {
            self.fault = None;
            self.retry_is_planned = false;
            self.outputs_are_off = false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use plc_core::PlcError;

    use super::*;
    use crate::fault::Cause;

    fn fault(cause: Cause) -> Fault {
        Fault { cause, cycle: 7 }
    }

    const LOST: Cause = Cause::Engine(PlcError::CommunicationLost);
    const ABSENT: Cause = Cause::Engine(PlcError::FieldbusNotInitialized);
    const LONG: Cause = Cause::Engine(PlcError::ScanTooLong { us: 9 });

    /// Applies `events` and expects each of them to be allowed.
    fn after(start: State, retries: bool, events: &[(Event, Option<Cause>)]) -> Machine {
        let mut machine = Machine::new(start, retries);
        for (event, cause) in events {
            let allowed = match cause {
                Some(cause) => machine.fail(*event, fault(*cause)),
                None => machine.handle(*event),
            };
            assert!(allowed, "{event:?} in {machine:?}");
        }
        machine
    }

    const UP: (Event, Option<Cause>) = (Event::BusStarted, None);

    /// Every situation the PLC can be in, with a name.
    fn situations() -> Vec<(&'static str, Machine)> {
        let program = Cause::Program {
            fault: plc_vm::VmFault {
                error: plc_vm::VmError::TooManySteps,
                pc: 0,
                this: 0,
                value: 0,
                task: 0,
            },
            generation: 1,
        };
        let run = |retries, events: &[_]| after(State::Run, retries, events);
        vec![
            ("starting", run(false, &[])),
            ("stop", after(State::Stop, false, &[UP])),
            ("run", run(false, &[UP])),
            (
                "program fault",
                run(false, &[UP, (Event::ProgramFault, Some(program))]),
            ),
            (
                "bus fault, stays",
                run(false, &[UP, (Event::ScanEnded, Some(LOST))]),
            ),
            (
                "bus fault, retries",
                run(true, &[UP, (Event::ScanEnded, Some(LOST))]),
            ),
        ]
    }

    #[test]
    fn exactly_the_transitions_of_the_table_are_allowed() {
        use Event::*;
        // For each situation: the events that are allowed, and the state they lead to.
        let allowed = [
            (
                "starting",
                vec![
                    (Stop, State::Starting),
                    (BusStarted, State::Run),
                    (BusDidNotStart, State::Fault),
                ],
            ),
            ("stop", vec![(Start, State::Run), (ScanEnded, State::Fault)]),
            (
                "run",
                vec![
                    (Stop, State::Stop),
                    (ProgramFault, State::Fault),
                    (ScanEnded, State::Fault),
                ],
            ),
            (
                "program fault",
                vec![
                    (Reset, State::Stop),
                    (Stop, State::Fault),
                    (ScanEnded, State::Fault),
                ],
            ),
            (
                "bus fault, stays",
                vec![(Reset, State::Starting), (Stop, State::Fault)],
            ),
            (
                "bus fault, retries",
                vec![
                    (Reset, State::Starting),
                    (RetryIsDue, State::Starting),
                    (Stop, State::Fault),
                ],
            ),
        ];
        let mut rows_used = [false; TRANSITIONS.len()];
        for ((name, machine), (expected_name, allowed)) in situations().into_iter().zip(allowed) {
            assert_eq!(name, expected_name);
            for event in Event::ALL {
                let mut after = machine;
                let was_allowed = after.fail(event, fault(LOST));
                let expected = allowed.iter().find(|(on, _)| *on == event);
                assert_eq!(was_allowed, expected.is_some(), "{event:?} in {name}");
                match expected {
                    Some((_, state)) => assert_eq!(after.state(), *state, "{event:?} in {name}"),
                    None => {
                        let (after, before) = (format!("{after:?}"), format!("{machine:?}"));
                        assert_eq!(after, before, "a refused event changes nothing");
                    }
                }
                for (i, (from, on, when, _)) in TRANSITIONS.iter().enumerate() {
                    if was_allowed && *from == machine.state && *on == event && machine.holds(*when)
                    {
                        rows_used[i] = true;
                    }
                }
            }
        }
        assert!(rows_used.iter().all(|used| *used), "{rows_used:?}");
    }

    #[test]
    fn the_first_start_leads_to_what_was_asked_for() {
        for asked in [State::Stop, State::Run] {
            assert_eq!(after(asked, false, &[]).state(), State::Starting);
            assert_eq!(after(asked, false, &[]).next(), Some(asked));
            let machine = after(asked, false, &[UP]);
            assert_eq!((machine.state(), machine.next()), (asked, None));
        }
        let machine = after(State::Run, false, &[(Event::Stop, None), UP]);
        assert_eq!(machine.state(), State::Stop);
    }

    #[test]
    fn a_reset_after_a_bus_fault_leads_to_stop_or_to_the_new_reason() {
        let lost = [UP, (Event::ScanEnded, Some(LOST)), (Event::Reset, None)];
        let mut machine = after(State::Run, false, &lost);
        assert_eq!(machine.fault(), None);
        assert_eq!(machine.next(), Some(State::Stop));
        let mut up = machine;
        assert!(up.handle(Event::BusStarted));
        assert_eq!(up.state(), State::Stop);
        assert!(machine.fail(Event::BusDidNotStart, fault(ABSENT)));
        assert_eq!(machine.fault(), Some(fault(ABSENT)));
        assert_eq!(machine.next(), None);
    }

    #[test]
    fn with_restart_it_goes_back_to_what_it_was() {
        let lost = (Event::ScanEnded, Some(LOST));
        let due = (Event::RetryIsDue, None);
        let absent = (Event::BusDidNotStart, Some(ABSENT));
        let stop = (Event::Stop, None);
        let reset = (Event::Reset, None);
        for (start, events, then) in [
            (State::Run, vec![UP, lost, due, UP], State::Run),
            (State::Run, vec![UP, lost, due, absent, due, UP], State::Run),
            (State::Run, vec![absent, due, UP], State::Run),
            (State::Run, vec![UP, lost, reset, UP], State::Run),
            (State::Run, vec![UP, stop, lost, due, UP], State::Stop),
            (State::Run, vec![UP, lost, stop, due, UP], State::Stop),
            (State::Run, vec![UP, lost, due, stop, UP], State::Stop),
            (
                State::Run,
                vec![UP, lost, due, stop, absent, due, UP],
                State::Stop,
            ),
            (State::Stop, vec![UP, lost, due, UP], State::Stop),
        ] {
            assert_eq!(after(start, true, &events).state(), then, "{events:?}");
        }
    }

    #[test]
    fn only_a_bus_fault_restarts_by_itself() {
        let machine = after(State::Run, true, &[UP, (Event::ScanEnded, Some(LONG))]);
        assert_eq!(machine.next(), None);
        // The program had stopped already: the first fault stays, and a person has to look.
        let (_, mut machine) = situations().swap_remove(3);
        machine.retries = true;
        let first = machine.fault();
        assert!(machine.fail(Event::ScanEnded, fault(LOST)));
        assert_eq!(machine.fault(), first);
        assert_eq!(machine.next(), None);
        assert!(machine.handle(Event::Reset));
        assert_eq!(machine.state(), State::Starting);
        assert_eq!(machine.next(), Some(State::Stop));
    }
}
