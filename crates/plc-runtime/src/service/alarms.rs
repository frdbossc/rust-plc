//! The list of alarms, their history, and acknowledging them.

use serde::Serialize;

use crate::alarms::{fitting, AcknowledgedView, AlarmPage, HistoryView, Which, HISTORY};
use crate::desk::PAGE_BYTES;

use super::{Result, Service, ServiceError, LARGEST_PAGE};

/// Entries of the history when the client doesn't say how many.
pub const DEFAULT_HISTORY: usize = 100;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AcknowledgeView {
    /// How many alarms were waiting and aren't any more.
    pub count: usize,
    /// These. Fewer than `count` when their names are very long, or when so many alarms change
    /// that the PLC could not store all of it.
    pub acknowledged: Vec<AcknowledgedView>,
}

impl Service {
    /// The alarms that are active or waiting, the newest first; or `all` of the program, in the
    /// order of the variables.
    pub fn alarms(&self, all: bool, offset: usize, limit: usize) -> Result<AlarmPage> {
        check_limit(limit, LARGEST_PAGE)?;
        let which = if all { Which::All } else { Which::Present };
        self.desk.alarms(self, which, offset, limit)
    }

    /// The newest first.
    pub fn alarm_history(&self, limit: usize) -> Result<Vec<HistoryView>> {
        check_limit(limit, HISTORY)?;
        let history = self.desk.alarm_history(limit);
        Ok(fitting(history.iter().map(HistoryView::from), PAGE_BYTES))
    }

    /// One alarm, or all that are waiting.
    pub fn acknowledge(&self, name: Option<&str>) -> Result<AcknowledgeView> {
        self.check_scan()?;
        let (count, acknowledged) = self.desk.acknowledge(self, name)?;
        let views = acknowledged.iter().map(AcknowledgedView::from);
        Ok(AcknowledgeView {
            count,
            acknowledged: fitting(views, PAGE_BYTES),
        })
    }
}

fn check_limit(limit: usize, most: usize) -> Result<()> {
    match limit > most {
        true => {
            let text = format!("limit is {limit}, and at most {most}");
            Err(ServiceError::Invalid(text))
        }
        false => Ok(()),
    }
}
