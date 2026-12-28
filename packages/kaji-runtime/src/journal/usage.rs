//! Only an inline report belongs to the most recent reservation. A reviewed
//! report can arrive after later reservations, answers and checkpoints.
use super::*;
use crate::session::{CacheSummary, ReviewedUsage, UsageSummary};

impl Journal {
    pub(super) fn check_report(&self, report: &ReviewedUsage) -> Result<(), Error> {
        if report.report_digest.len() != 64
            || !report
                .report_digest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(Error::Denied);
        }
        let end = self.position(Some(&report.reserved_cursor))?;
        let reserved = &self.events[end.checked_sub(1).ok_or(Error::Conflict)?];
        if reserved.turn != Some(report.turn) || reserved.change != Change::Reserved(report.attempt)
        {
            return Err(Error::Conflict);
        }
        // Limit implicit attribution to the original reservation's interval.
        // A stop before dispatch or an active stream cannot receive a report.
        let mut prepared = false;
        let mut uncertain = false;
        for row in self.events[end..]
            .iter()
            .take_while(|e| !matches!(e.change, Change::Reserved(_)))
        {
            match row.change {
                Change::Prepared { .. } if row.revision == reserved.revision => prepared = true,
                Change::Usage { .. } | Change::NotSent(_) => return Err(Error::Conflict),
                Change::ReconciliationRequired if row.turn == reserved.turn => uncertain = true,
                _ => {}
            }
        }
        if !prepared
            || !uncertain
            || self.events.iter().any(|e| {
                matches!(&e.change, Change::LateUsage(old)
                if old.attempt == report.attempt || old.report_digest == report.report_digest)
            })
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub(crate) fn usage(&self) -> Result<UsageSummary, Error> {
        let mut missing = std::collections::BTreeSet::new();
        let mut reservations = 0;
        let mut reviewed_reports = 0;
        let mut reconciliation_required = false;
        let mut cache = CacheSummary::default();
        let (mut input_tokens, mut output_tokens) = (0u128, 0u128);
        for event in &self.events {
            let (attempt, input, output, counters) = match &event.change {
                Change::ReconciliationRequired => {
                    reconciliation_required = true;
                    continue;
                }
                Change::Reserved(n) => {
                    reservations += 1;
                    if reservations != *n {
                        return Err(Error::Conflict);
                    }
                    missing.insert(*n);
                    continue;
                }
                Change::Usage {
                    input,
                    output,
                    cache,
                } => (reservations, *input, *output, *cache),
                Change::LateUsage(report) => {
                    reviewed_reports += 1;
                    (report.attempt, report.input, report.output, report.cache)
                }
                _ => continue,
            };
            if !missing.remove(&attempt) {
                return Err(Error::Conflict);
            }
            cache.record(input, counters);
            input_tokens += u128::from(input);
            output_tokens += u128::from(output);
        }
        if self.attempt != reservations {
            return Err(Error::Conflict);
        }
        let missing_reports = missing.len() as u64;
        Ok(UsageSummary {
            revision: self.head(),
            cursor: self.cursor(self.events.len()),
            reservations,
            reports: reservations - missing_reports,
            reviewed_reports,
            missing_reports,
            first_missing: missing.first().copied(),
            cache,
            input_tokens,
            output_tokens,
            outstanding: self.reserved.then_some(self.attempt),
            reconciliation_required,
        })
    }
}
