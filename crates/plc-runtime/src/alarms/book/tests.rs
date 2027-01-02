use plc_vm::{AlarmClass, CopyPlan, CopyRange, LinkPlan};

use super::super::{queue, Follow, HistoryView, Moment, Reporter, Watch, QUEUE};
use super::*;

fn alarm(path: &str, at: u32) -> Arc<Alarm> {
    Arc::new(Alarm {
        path: path.to_string(),
        active: at,
        waiting: at + 1,
        class: AlarmClass::Error,
        text: format!("text of {path}").into(),
    })
}

fn history(book: &Book, limit: usize) -> Vec<HistoryView> {
    book.history(limit).iter().map(HistoryView::from).collect()
}

fn report(event: Event, cycle: u64) -> Report {
    Report {
        event,
        cycle,
        unix_ms: 1_000 + cycle,
        generation: 1,
        token: 0,
    }
}

fn book(alarms: &[&str]) -> (Reporter, Book) {
    let (reporter, reports) = queue();
    let alarms: List = (0..)
        .zip(alarms)
        .map(|(n, path)| alarm(path, 200 + 10 * n))
        .collect();
    (reporter, Book::new(reports, 1, alarms))
}

// A-3.1
#[test]
fn the_history_has_the_last_1000_changes_in_their_order() {
    let (mut reporter, book) = book(&["Main.a", "Main.b"]);
    for cycle in 0..1_500 {
        reporter.push(report(Event::Came((cycle % 2) as u16), cycle));
    }
    reporter.push(report(Event::Gone(1), 1_500));
    book.update(1);
    let all = history(&book, HISTORY);
    assert_eq!(all.len(), 1_000);
    assert!(all.windows(2).all(|two| two[0].seq == two[1].seq + 1));
    assert!(all.windows(2).all(|two| two[0].cycle == two[1].cycle + 1));
    let expected = HistoryView {
        seq: 1_501,
        name: Some("Main.b".to_string()),
        change: "gone",
        class: Some("Error"),
        text: "text of Main.b".to_string(),
        cycle: 1_500,
        unix_ms: 2_500,
    };
    assert_eq!(all[0], expected);
    assert_eq!(history(&book, 3), all[..3]);
}

// A-3.3
#[test]
fn an_entry_tells_how_many_changes_are_missing() {
    let (mut reporter, book) = book(&["Main.a"]);
    for cycle in 0..QUEUE as u64 + 7 {
        reporter.push(report(Event::Came(0), cycle));
    }
    book.update(1);
    assert_eq!(history(&book, 1)[0].cycle, QUEUE as u64 - 1);
    // Before the next one. When there is none, the start of the next turn asks for it.
    reporter.push(report(Event::Gone(0), 50_000));
    book.update(1);
    let last: Vec<_> = history(&book, 3);
    let found: Vec<_> = last
        .iter()
        .map(|e| (e.change, e.seq, e.name.is_some()))
        .collect();
    let end = QUEUE as u64;
    assert_eq!(
        found,
        [
            ("gone", end + 2, true),
            ("missing", end + 1, false),
            ("came", end, true)
        ]
    );
    assert_eq!(last[1].text, "7 changes came too fast and are missing here");
}

// A-3.2
#[test]
fn the_log_has_at_most_50_lines_in_a_second_and_one_with_the_number_of_the_rest() {
    let mut limit = LineLimit::new(Instant::now());
    let start = Instant::now() + SECOND;
    assert_eq!(limit.begin(start), None);
    let written = |limit: &mut LineLimit| (0..80).filter(|_| limit.is_allowed()).count();
    assert_eq!(written(&mut limit), 50);
    assert_eq!(limit.begin(start + SECOND / 2), None);
    assert_eq!(written(&mut limit), 0);
    assert_eq!(limit.begin(start + SECOND), Some(110));
    assert_eq!(written(&mut limit), 50);
    assert_eq!(limit.begin(start + 2 * SECOND), Some(30));
    assert_eq!(limit.begin(start + 3 * SECOND), None);
}

#[test]
fn a_name_is_the_one_of_the_program_that_reported_it() {
    let (mut reporter, book) = book(&["Main.a", "Main.old"]);
    let new: List = vec![alarm("Main.new", 200)].into();
    book.add_program(2, new);
    reporter.push(report(Event::Came(1), 1));
    let of_new = |event| Report {
        generation: 2,
        ..report(event, 2)
    };
    reporter.push(of_new(Event::Came(0)));
    // The scan has not given back the old program yet.
    book.update(1);
    reporter.push(report(Event::Removed(1), 3));
    book.update(2);
    let names: Vec<_> = history(&book, 9)
        .into_iter()
        .map(|e| e.name.unwrap())
        .collect();
    assert_eq!(names, ["Main.old", "Main.new", "Main.old"]);
    assert_eq!(
        lock(&book.0).lists.0.len(),
        1,
        "the old one is not needed any more"
    );
}

#[test]
fn each_request_gets_what_it_has_acknowledged_itself() {
    let (mut reporter, book) = book(&["Main.a", "Main.b", "Main.c"]);
    let (first, second) = (book.ask(), book.ask());
    let by = |token, alarm, is_active| Report {
        token,
        ..report(Event::Acknowledged { alarm, is_active }, 1)
    };
    reporter.push(by(first, 0, true));
    reporter.push(by(0, 1, true));
    reporter.push(by(second, 2, false));
    let names = |token| -> Vec<_> {
        let list = book.acknowledged_by(token).into_iter();
        list.map(|done| (done.alarm.path.clone(), done.is_active))
            .collect()
    };
    assert_eq!(names(second), [("Main.c".to_string(), false)]);
    assert_eq!(names(first), [("Main.a".to_string(), true)]);
    assert_eq!(names(first), []);
    assert_eq!(history(&book, 9).len(), 3);
}

#[test]
fn an_alarm_is_followed_only_when_its_values_are_copied() {
    let old = [
        alarm("Main.a", 200),
        alarm("Main.b", 300),
        alarm("Main.c", 400),
    ];
    let new = [
        alarm("Main.new", 200),
        alarm("Main.c", 210),
        alarm("Main.a", 508),
        alarm("Main.b", 600),
    ];
    let range = |from, to, len| CopyRange { from, to, len };
    // `Main.b` has the same path, but another block around it.
    let plan = CopyPlan {
        links: LinkPlan::default(),
        ranges: [range(192, 500, 16), range(396, 206, 8)].into(),
    };
    let follow = Follow::new(&old, &new, &plan);
    assert_eq!(*follow.from, [None, Some(2), Some(0), None]);
    assert_eq!(*follow.removed, [1]);
    assert_eq!(Follow::new(&[], &[], &plan), Follow::default());
}

/// Only a file that somebody made by hand has alarms that start as active.
#[test]
fn the_counts_are_right_when_start_values_are_active() {
    let old = [alarm("Main.a", 0), alarm("Main.b", 2)];
    let new = [alarm("Main.a", 0), alarm("Main.c", 2)];
    let (mut reporter, _reports) = queue();
    let mut before = Watch::new(&old, &[0; 4]);
    before.look(&[1, 0, 0, 0], &mut reporter, report(Event::Missing(0), 7));
    assert_eq!(before.counts(), (1, 0));
    let mut after = Watch::new(&new, &[1; 4]);
    assert_eq!(after.counts(), (2, 2));
    let plan = CopyPlan {
        links: LinkPlan::default(),
        ranges: [CopyRange {
            from: 0,
            to: 0,
            len: 2,
        }]
        .into(),
    };
    let follow = Follow::new(&old, &new, &plan);
    after.take_over(
        &before,
        &follow,
        &mut reporter,
        report(Event::Missing(0), 8),
    );
    assert_eq!(after.counts(), (2, 1));
    assert_eq!(after.moments()[0].came_cycle, 7);
    after.look(&[0; 4], &mut reporter, report(Event::Missing(0), 9));
    assert_eq!(after.counts(), (0, 0));
    assert_ne!(after.moments()[1], Moment::default());
}
