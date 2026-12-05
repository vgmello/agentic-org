//! Consumer-owned source contract for the Inbox composition root. Domains never depend on
//! this module. Each source returns counts and items from one read view, or fails as a unit.
use org_proto::attachments::AttachmentFilter;
use org_proto::inbox::{InboxCounts, InboxItem, InboxKind, InboxPosition, InboxState};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

mod approvals_source;
mod hint;
mod list;
mod org_source;
mod recovery_source;
mod reviews_source;
pub(crate) use approvals_source::PendingApprovalsInboxSource;
pub(crate) use hint::Hint;
pub(crate) use recovery_source::RecoveryInboxSource;

/// HQ's real source registration and the clock also used by hint delivery.
pub(crate) struct Hq {
    pub(crate) sources: Vec<Arc<dyn Source>>,
    pub(crate) clock: Clock,
    pub(crate) list_office: Option<Arc<org_office::Office>>,
}

impl Hq {
    /// HQ's inbox over `office`: this module's organization source first, then the `sources`
    /// the composition root registers (`office_runtime::hq_inbox`: the mailbox and the
    /// budget), and a clock with a fresh random epoch. The inbox imports no source's module.
    pub(crate) fn new(
        office: Arc<org_office::Office>,
        sources: Vec<Arc<dyn Source>>,
    ) -> std::io::Result<Self> {
        let mut epoch = [0; 16];
        org_platform::confinement::fill_entropy(&mut epoch)?;
        let office_id = office.info().office_id.clone();
        let snapshot_office = Arc::clone(&office);
        let source = org_source::OrgSource::new(
            Box::new(move || {
                snapshot_office.org_snapshot().map_err(|error| {
                    crate::logged("inbox.org", &error);
                    SourceFailure
                })
            }),
            office_id,
        );
        let reviews = reviews_source::ReviewInboxSource::new(Arc::clone(&office));
        let mut all: Vec<Arc<dyn Source>> = Vec::with_capacity(sources.len() + 2);
        all.push(Arc::new(source));
        all.push(Arc::new(reviews));
        all.extend(sources);
        Ok(Self {
            sources: all,
            clock: Clock::new(format!("{:032x}", u128::from_be_bytes(epoch))),
            list_office: Some(office),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keyset {
    pub created_at_ms: Option<u64>,
    pub reference: String,
}

impl Keyset {
    pub fn of(item: &InboxItem) -> Self {
        Self {
            created_at_ms: item.created_at_ms,
            reference: item.reference.clone(),
        }
    }
    /// Descending known times, then unknown times; refs break ties in ascending order.
    pub fn admits(&self, item: &InboxItem) -> bool {
        self.created_at_ms
            .cmp(&item.created_at_ms)
            .then_with(|| item.reference.cmp(&self.reference))
            .is_gt()
    }
}

/// A source applies the keyset and filters before its item cap. Counts ignore all filters.
pub struct Query<'a> {
    pub state: InboxState,
    pub kinds: Option<&'a [InboxKind]>,
    pub project: Option<&'a str>,
    pub team: Option<&'a str>,
    pub after: Option<&'a Keyset>,
    /// `has:image` / `has:file` (`TASK-98.2`): only items whose files pass.
    pub has: AttachmentFilter,
    /// Zero requests counts only; other reads return at most 500 items per source.
    pub limit: usize,
}

impl Query<'_> {
    /// Whether `item`'s files pass the `has:image` / `has:file` filter.
    pub fn admits_files(&self, item: &InboxItem) -> bool {
        self.has
            .admits(item.attachments.iter().map(|file| file.mime_type.as_str()))
    }
}

pub struct SourceRead {
    pub items: Vec<InboxItem>,
    pub counts: InboxCounts,
}

#[derive(Debug)]
pub struct SourceFailure;

/// An atomic read failure omits both this source's items and its counts.
pub trait Source: Send + Sync {
    fn name(&self) -> &'static str;
    fn read(&self, query: &Query<'_>) -> Result<SourceRead, SourceFailure>;
}

pub struct Totals {
    pub counts: InboxCounts,
    pub degraded: Vec<String>,
}

pub struct Read {
    pub items: Vec<InboxItem>,
    pub totals: Totals,
}

/// Capture the position before reading any source, including one that commits during a read.
pub fn read(clock: &Clock, sources: &[&dyn Source], query: &Query<'_>) -> (InboxPosition, Read) {
    let position = clock.as_of();
    (position, collect(sources, query))
}

/// The same atomic source reads and aggregation power list and the count-only hint path.
fn collect(sources: &[&dyn Source], query: &Query<'_>) -> Read {
    let mut result = Read {
        items: vec![],
        totals: Totals {
            counts: InboxCounts::default(),
            degraded: vec![],
        },
    };
    for source in sources {
        let read = source.read(query).ok().and_then(|read| {
            let a = &result.totals.counts;
            let b = &read.counts;
            Some((
                read.items,
                InboxCounts {
                    approvals: a.approvals.checked_add(b.approvals)?,
                    questions: a.questions.checked_add(b.questions)?,
                    decisions: a.decisions.checked_add(b.decisions)?,
                    problems: a.problems.checked_add(b.problems)?,
                    reviews: a.reviews.checked_add(b.reviews)?,
                    total: a.total.checked_add(b.total)?,
                },
            ))
        });
        if let Some((items, counts)) = read {
            result.items.extend(items);
            result.totals.counts = counts;
        } else {
            result.totals.degraded.push(source.name().to_owned());
        }
    }
    result.items.sort_by(|a, b| {
        b.created_at_ms
            .cmp(&a.created_at_ms)
            .then_with(|| a.reference.cmp(&b.reference))
    });
    result.items.truncate(query.limit);
    for item in &mut result.items {
        item.bound_text();
    }
    result
}

/// Recompute unfiltered counts once per relevant committed change. No item read is needed.
pub fn recount(sources: &[&dyn Source]) -> Totals {
    collect(
        sources,
        &Query {
            state: InboxState::Open,
            kinds: None,
            project: None,
            team: None,
            after: None,
            has: AttachmentFilter::default(),
            limit: 0,
        },
    )
    .totals
}

/// One clock shared by list and hint; sample `as_of` before the first source read.
pub struct Clock {
    epoch: String,
    seq: AtomicU64,
}

impl Clock {
    pub fn new(epoch: String) -> Self {
        Self {
            epoch,
            seq: AtomicU64::new(0),
        }
    }
    pub fn as_of(&self) -> InboxPosition {
        InboxPosition {
            epoch: self.epoch.clone(),
            seq: self.seq.load(Ordering::Acquire),
        }
    }
    fn observe_org_head(&self, seq: u64) {
        self.seq.fetch_max(seq, Ordering::AcqRel);
    }

    /// a2 calls this after a committed relevant change, independently of emission throttling.
    pub fn changed(&self) {
        self.seq
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_add(1))
            .expect("inbox sequence exhausted");
    }
}

#[cfg(test)]
mod tests;
