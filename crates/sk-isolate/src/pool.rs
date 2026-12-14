//! The slot table of a shared pool, kept by the app: who holds each slot and who waits for one.
use crate::PENDING_LIMIT;
use std::collections::VecDeque;

pub const MAX_SLOTS: u32 = 1024;
pub const PAGE: u64 = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    App,
    Isolate,
}

impl Side {
    pub fn other(self) -> Self {
        match self {
            Self::App => Self::Isolate,
            Self::Isolate => Self::App,
        }
    }

    fn at(self) -> usize {
        self as usize
    }
}

/// What a sender passed with a slot.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Sent {
    pub len: u64,
    pub tag: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Free,
    /// Held by a side, by an acquire or with what was sent.
    Held(Side, Option<Sent>),
    /// Sent to a side, waiting for its receive.
    Queued(Side, Sent),
}

/// A waiter of `side` gets `slot`: acquired, or received with what was sent.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Grant {
    pub side: Side,
    pub request: u64,
    pub slot: u32,
    pub sent: Option<Sent>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refusal {
    /// The pool is closed.
    Closed,
    /// The isolate ended; nothing more moves.
    Ended,
    /// Too many waiters on this side.
    Full,
    /// Not the side's to give: an unknown slot, one the side does not hold, a length over the slot
    /// size or a request id already waiting.
    Invalid,
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub struct Counts {
    pub free: u32,
    pub app: u32,
    pub isolate: u32,
    pub to_app: u32,
    pub to_isolate: u32,
}

pub struct Table {
    size: u64,
    slots: Vec<State>,
    free: VecDeque<u32>,
    acquirers: VecDeque<(Side, u64)>,
    queued: [VecDeque<u32>; 2],
    receivers: [VecDeque<u64>; 2],
    closed: bool,
    ended: bool,
}

type Outcome<T> = Result<T, Refusal>;

impl Table {
    pub fn new(slots: u32, size: u64) -> Self {
        Self {
            size,
            slots: vec![State::Free; slots as usize],
            free: (0..slots).collect(),
            acquirers: VecDeque::new(),
            queued: Default::default(),
            receivers: Default::default(),
            closed: false,
            ended: false,
        }
    }

    pub fn slot_size(&self) -> u64 {
        self.size
    }

    pub fn len(&self) -> u32 {
        self.slots.len() as u32
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub fn closed(&self) -> bool {
        self.closed
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    fn open(&self) -> Outcome<()> {
        if self.ended {
            Err(Refusal::Ended)
        } else if self.closed {
            Err(Refusal::Closed)
        } else {
            Ok(())
        }
    }

    pub fn waiting(&self, side: Side) -> usize {
        self.acquirers.iter().filter(|(s, _)| *s == side).count() + self.receivers[side.at()].len()
    }

    fn admit(&self, side: Side, request: u64) -> Outcome<()> {
        if self.acquirers.contains(&(side, request)) || self.receivers[side.at()].contains(&request)
        {
            return Err(Refusal::Invalid);
        }
        if self.waiting(side) >= PENDING_LIMIT {
            return Err(Refusal::Full);
        }
        Ok(())
    }

    /// A free slot for `request`, now or when one is released; waiters of both sides in arrival order.
    /// After the isolate ended the app still acquires what is free.
    pub fn acquire(&mut self, side: Side, request: u64) -> Outcome<Option<Grant>> {
        if self.closed {
            return Err(Refusal::Closed);
        }
        if self.ended && side == Side::Isolate {
            return Err(Refusal::Ended);
        }
        self.admit(side, request)?;
        if self.acquirers.is_empty()
            && let Some(slot) = self.free.pop_front()
        {
            self.slots[slot as usize] = State::Held(side, None);
            return Ok(Some(Grant {
                side,
                request,
                slot,
                sent: None,
            }));
        }
        self.acquirers.push_back((side, request));
        Ok(None)
    }

    /// The next slot sent to `side`, now or when one is sent, in send order.
    pub fn receive(&mut self, side: Side, request: u64) -> Outcome<Option<Grant>> {
        self.open()?;
        self.admit(side, request)?;
        if let Some(slot) = self.queued[side.at()].pop_front() {
            return Ok(Some(self.hand(side, request, slot)));
        }
        self.receivers[side.at()].push_back(request);
        Ok(None)
    }

    /// Stops waiting; false when the request already has its slot (or never waited).
    pub fn cancel(&mut self, side: Side, request: u64) -> bool {
        if let Some(i) = self.acquirers.iter().position(|w| *w == (side, request)) {
            self.acquirers.remove(i);
            return true;
        }
        let receivers = &mut self.receivers[side.at()];
        if let Some(i) = receivers.iter().position(|r| *r == request) {
            receivers.remove(i);
            return true;
        }
        false
    }

    fn held(&self, side: Side, slot: u32) -> Outcome<Option<Sent>> {
        match self.slots.get(slot as usize) {
            Some(State::Held(holder, via)) if *holder == side => Ok(*via),
            _ => Err(Refusal::Invalid),
        }
    }

    fn hand(&mut self, side: Side, request: u64, slot: u32) -> Grant {
        let State::Queued(_, sent) = self.slots[slot as usize] else {
            unreachable!("a queued slot")
        };
        self.slots[slot as usize] = State::Held(side, Some(sent));
        Grant {
            side,
            request,
            slot,
            sent: Some(sent),
        }
    }

    /// Checks a send before the sender gives up its lease.
    pub fn check_send(&self, side: Side, slot: u32, len: u64) -> Outcome<()> {
        self.held(side, slot)?;
        if len > self.size {
            return Err(Refusal::Invalid);
        }
        self.open()
    }

    /// Gives a held slot to the other side.
    pub fn send(&mut self, side: Side, slot: u32, sent: Sent) -> Outcome<Option<Grant>> {
        self.check_send(side, slot, sent.len)?;
        let to = side.other();
        self.slots[slot as usize] = State::Queued(to, sent);
        if let Some(request) = self.receivers[to.at()].pop_front() {
            return Ok(Some(self.hand(to, request, slot)));
        }
        self.queued[to.at()].push_back(slot);
        Ok(None)
    }

    /// Returns a held slot to the free list, for the first waiting acquire.
    pub fn release(&mut self, side: Side, slot: u32) -> Outcome<Option<Grant>> {
        self.held(side, slot)?;
        Ok(self.free_slot(slot))
    }

    fn free_slot(&mut self, slot: u32) -> Option<Grant> {
        self.slots[slot as usize] = State::Free;
        if self.closed {
            self.free.push_back(slot);
            return None;
        }
        match self.acquirers.pop_front() {
            Some((side, request)) => {
                self.slots[slot as usize] = State::Held(side, None);
                Some(Grant {
                    side,
                    request,
                    slot,
                    sent: None,
                })
            }
            None => {
                self.free.push_back(slot);
                None
            }
        }
    }

    /// A grant that found its request gone: an acquired slot is freed, a received one goes back to
    /// the front of its side's queue.
    pub fn decline(&mut self, side: Side, slot: u32) -> Outcome<Option<Grant>> {
        let Some(sent) = self.held(side, slot)? else {
            return Ok(self.free_slot(slot));
        };
        if self.closed || self.ended {
            return Ok(self.free_slot(slot));
        }
        self.slots[slot as usize] = State::Queued(side, sent);
        if let Some(request) = self.receivers[side.at()].pop_front() {
            return Ok(Some(self.hand(side, request, slot)));
        }
        self.queued[side.at()].push_front(slot);
        Ok(None)
    }

    fn drain(&mut self) -> Vec<(Side, u64)> {
        let mut waiting: Vec<_> = self.acquirers.drain(..).collect();
        for side in [Side::App, Side::Isolate] {
            waiting.extend(self.receivers[side.at()].drain(..).map(|r| (side, r)));
        }
        waiting
    }

    /// Stops new handoffs. Returns the waiters to reject; slots sent but not received are freed.
    pub fn close(&mut self) -> Vec<(Side, u64)> {
        self.closed = true;
        for side in [Side::App, Side::Isolate] {
            for slot in std::mem::take(&mut self.queued[side.at()]) {
                self.free_slot(slot);
            }
        }
        self.drain()
    }

    /// The isolate's side is gone: what it held or had not yet received is free again. Returns the
    /// waiters that get a slot from it.
    pub fn reclaim(&mut self) -> Vec<Grant> {
        let mut grants = Vec::new();
        for queue in &mut self.queued {
            queue.clear();
        }
        for slot in 0..self.slots.len() as u32 {
            if matches!(
                self.slots[slot as usize],
                State::Held(Side::Isolate, _) | State::Queued(..)
            ) {
                grants.extend(self.free_slot(slot));
            }
        }
        grants
    }

    /// The isolate ended: returns the waiters to reject. Its slots come back with [`Table::reclaim`]
    /// once its side has stopped.
    pub fn end(&mut self) -> Vec<(Side, u64)> {
        self.ended = true;
        self.drain()
    }

    pub fn counts(&self) -> Counts {
        let mut c = Counts::default();
        for s in &self.slots {
            match s {
                State::Free => c.free += 1,
                State::Held(Side::App, _) => c.app += 1,
                State::Held(Side::Isolate, _) => c.isolate += 1,
                State::Queued(Side::App, _) => c.to_app += 1,
                State::Queued(Side::Isolate, _) => c.to_isolate += 1,
            }
        }
        c
    }

    /// Slots in use by neither side: free, or sent and not received.
    pub fn idle(&self) -> bool {
        self.slots.iter().all(|s| !matches!(s, State::Held(..)))
    }
}

/// Bytes a pool of `slots` slots of at least `size` bytes maps, with each slot rounded up to the page.
pub fn layout(slots: u32, size: u64) -> Option<(u64, u64)> {
    let slot = size.checked_next_multiple_of(PAGE)?;
    Some((slot, slot.checked_mul(u64::from(slots))?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Side::*;

    fn sent(len: u64, tag: u32) -> Sent {
        Sent { len, tag }
    }

    #[test]
    fn waiters_of_both_sides_get_released_slots_in_arrival_order() {
        let mut t = Table::new(2, 16);
        let a = t.acquire(App, 1).unwrap().unwrap();
        let b = t.acquire(Isolate, 1).unwrap().unwrap();
        assert_eq!((a.slot, b.slot), (0, 1));
        assert_eq!(t.acquire(Isolate, 2), Ok(None));
        assert_eq!(t.acquire(App, 2), Ok(None));
        assert_eq!(
            t.release(App, 0).unwrap().map(|g| (g.side, g.request)),
            Some((Isolate, 2))
        );
        assert_eq!(
            t.release(Isolate, 1).unwrap().map(|g| (g.side, g.request)),
            Some((App, 2))
        );
        assert_eq!(t.counts().free, 0);
    }

    #[test]
    fn a_free_slot_waits_behind_earlier_acquirers() {
        let mut t = Table::new(1, 16);
        t.acquire(App, 1).unwrap().unwrap();
        assert_eq!(t.acquire(App, 2), Ok(None));
        assert!(t.cancel(App, 2));
        assert_eq!(t.release(App, 0), Ok(None));
        assert_eq!(t.counts().free, 1, "a cancelled acquire takes nothing");
        assert!(t.acquire(App, 3).unwrap().is_some());
    }

    #[test]
    fn sends_arrive_in_order_and_only_from_the_holder() {
        let mut t = Table::new(3, 4096);
        for r in 0..3 {
            t.acquire(App, r).unwrap().unwrap();
        }
        assert_eq!(t.send(Isolate, 0, sent(1, 0)), Err(Refusal::Invalid));
        assert_eq!(t.send(App, 0, sent(4097, 0)), Err(Refusal::Invalid));
        assert_eq!(t.send(App, 3, sent(1, 0)), Err(Refusal::Invalid));
        t.send(App, 2, sent(5, 7)).unwrap();
        t.send(App, 0, sent(0, 8)).unwrap();
        let first = t.receive(Isolate, 10).unwrap().unwrap();
        assert_eq!((first.slot, first.sent), (2, Some(sent(5, 7))));
        assert_eq!(
            t.release(App, 2),
            Err(Refusal::Invalid),
            "no longer the app's"
        );
        assert_eq!(t.receive(Isolate, 11).unwrap().unwrap().slot, 0);
        assert_eq!(t.receive(Isolate, 12), Ok(None));
        let reply = t.send(App, 1, sent(4096, 9)).unwrap().unwrap();
        assert_eq!((reply.request, reply.slot), (12, 1));
        t.send(Isolate, 2, sent(5, 7)).unwrap();
        assert_eq!(t.receive(App, 1).unwrap().unwrap().slot, 2);
    }

    #[test]
    fn a_declined_receive_goes_back_to_the_front() {
        let mut t = Table::new(2, 16);
        for r in 0..2 {
            t.acquire(App, r).unwrap().unwrap();
        }
        t.send(App, 0, sent(1, 1)).unwrap();
        t.send(App, 1, sent(2, 2)).unwrap();
        let g = t.receive(Isolate, 5).unwrap().unwrap();
        assert_eq!(t.decline(Isolate, g.slot), Ok(None));
        assert_eq!(
            t.receive(Isolate, 6).unwrap().unwrap().sent,
            Some(sent(1, 1))
        );
        assert_eq!(t.decline(App, 1), Err(Refusal::Invalid));
    }

    #[test]
    fn duplicate_and_excess_waiters_are_refused() {
        let mut t = Table::new(1, 16);
        t.acquire(Isolate, 0).unwrap().unwrap();
        assert_eq!(t.acquire(Isolate, 1), Ok(None));
        assert_eq!(t.receive(Isolate, 1), Err(Refusal::Invalid));
        for r in 2..=PENDING_LIMIT as u64 {
            assert_eq!(t.receive(Isolate, r), Ok(None));
        }
        assert_eq!(t.acquire(Isolate, u64::MAX), Err(Refusal::Full));
        assert_eq!(t.acquire(App, 0), Ok(None), "the app has its own count");
    }

    #[test]
    fn close_rejects_waiters_and_drops_unreceived_sends() {
        let mut t = Table::new(3, 16);
        for r in 0..3 {
            t.acquire(App, r).unwrap().unwrap();
        }
        t.send(App, 0, sent(1, 0)).unwrap();
        let g = t.receive(Isolate, 1).unwrap().unwrap();
        t.send(App, 1, sent(1, 0)).unwrap();
        assert_eq!(t.receive(App, 4), Ok(None));
        let waiting = t.close();
        assert_eq!(waiting, vec![(App, 4)]);
        assert_eq!(t.acquire(App, 5), Err(Refusal::Closed));
        assert_eq!(t.send(App, 2, sent(1, 0)), Err(Refusal::Closed));
        assert_eq!(
            t.counts(),
            Counts {
                free: 1,
                app: 1,
                isolate: 1,
                ..Counts::default()
            }
        );
        t.reclaim();
        assert_eq!(t.release(Isolate, g.slot), Err(Refusal::Invalid));
        assert_eq!(t.release(App, 2), Ok(None));
        assert!(t.idle());
        assert_eq!(t.counts().free, 3);
    }

    #[test]
    fn an_ended_isolate_gives_back_its_slots_and_keeps_the_apps() {
        let mut t = Table::new(3, 16);
        for r in 0..3 {
            t.acquire(App, r).unwrap().unwrap();
        }
        t.send(App, 0, sent(1, 0)).unwrap();
        t.receive(Isolate, 9).unwrap().unwrap();
        t.send(App, 1, sent(1, 0)).unwrap();
        assert_eq!(t.acquire(App, 3), Ok(None));
        assert_eq!(t.end(), vec![(App, 3)]);
        assert_eq!(t.counts().isolate, 1, "until its side has stopped");
        assert_eq!(t.reclaim(), vec![]);
        assert_eq!(
            t.counts(),
            Counts {
                free: 2,
                app: 1,
                ..Counts::default()
            }
        );
        assert_eq!(
            t.acquire(App, 4).unwrap().map(|g| g.slot),
            Some(0),
            "its slots came back"
        );
        assert_eq!(t.receive(App, 5), Err(Refusal::Ended));
        assert_eq!(t.acquire(Isolate, 6), Err(Refusal::Ended));
        assert_eq!(t.release(App, 2), Ok(None));
    }

    #[test]
    fn what_a_stopped_isolate_held_goes_to_the_apps_waiters() {
        let mut t = Table::new(2, 16);
        t.acquire(Isolate, 1).unwrap().unwrap();
        t.acquire(Isolate, 2).unwrap().unwrap();
        assert_eq!(t.end(), vec![]);
        assert_eq!(
            t.acquire(App, 3),
            Ok(None),
            "the app waits while the isolate lingers"
        );
        let grants = t.reclaim();
        assert_eq!(
            grants,
            vec![Grant {
                side: App,
                request: 3,
                slot: 0,
                sent: None
            }]
        );
        assert_eq!(
            t.counts(),
            Counts {
                free: 1,
                app: 1,
                ..Counts::default()
            }
        );
    }

    #[test]
    fn slots_round_up_to_pages() {
        assert_eq!(layout(3, 1920 * 1080 * 4), Some((8_294_400, 24_883_200)));
        assert_eq!(layout(1, 1), Some((PAGE, PAGE)));
        assert_eq!(layout(2, u64::MAX), None);
    }
}
