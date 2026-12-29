use super::{
    arrays, class, enc_f64, enc_i32, js, ty, Calls, Header, NativeCell, ProtocolIterator, UNDEF,
};
use redjs::webapi::util::dec_f64;

const START: i32 = 0;
const YIELD: i32 = 1;
const EXECUTING: i32 = 2;
const COMPLETED: i32 = 3;

pub(super) fn create(
    c: &mut Calls<'_>,
    id: u32,
    iter: ProtocolIterator,
    callback: u64,
    count: f64,
) -> Result<u64, String> {
    super::create(
        c,
        class::ITERATOR_HELPER,
        ty::JS_ITERATOR_HELPER,
        js::ITERATOR_HELPER_PROTOTYPE,
        &[
            enc_i32(START),
            enc_i32(id as i32),
            iter.object,
            iter.next,
            callback,
            enc_f64(count),
            UNDEF,
            UNDEF,
        ],
    )
}

struct Helper {
    id: u32,
    iter: ProtocolIterator,
    callback: u64,
    count: f64,
    inner: Option<ProtocolIterator>,
}

impl Helper {
    fn close(&self, c: &mut Calls<'_>) -> Result<Option<u64>, String> {
        if let Some(inner) = &self.inner {
            inner
                .close(c)
                .inspect_err(|_| self.iter.close_after_error(c))?;
        }
        self.iter.close(c)?;
        Ok(None)
    }

    fn next(&mut self, c: &mut Calls<'_>) -> Result<Option<u64>, String> {
        if self.id == js::ITERATOR_PROTO_TAKE {
            if self.count == 0. {
                return self.close(c);
            }
            self.count -= 1.;
            return self.iter.step(c);
        }
        if self.id == js::ITERATOR_PROTO_DROP {
            while self.count > 0. {
                if self.iter.step_result(c)?.is_none() {
                    return Ok(None);
                }
                self.count -= 1.;
            }
            return self.iter.step(c);
        }
        loop {
            if let Some(inner) = &self.inner {
                let value = inner
                    .step(c)
                    .inspect_err(|_| self.iter.close_after_error(c))?;
                if value.is_some() {
                    return Ok(value);
                }
                self.inner = None;
            }
            let Some(value) = self.iter.step(c)? else {
                return Ok(None);
            };
            let result = c
                .host_call(self.callback, UNDEF, &[value, enc_f64(self.count)])
                .inspect_err(|_| self.iter.close_after_error(c))?;
            self.count += 1.;
            match self.id {
                js::ITERATOR_PROTO_MAP => return Ok(Some(result)),
                js::ITERATOR_PROTO_FILTER if c.truthy(result) => return Ok(Some(value)),
                js::ITERATOR_PROTO_FILTER => {}
                js::ITERATOR_PROTO_FLAT_MAP => {
                    let inner = super::flattenable(c, result, false)
                        .inspect_err(|_| self.iter.close_after_error(c))?;
                    self.inner = Some(inner);
                }
                _ => return Err("Invalid iterator helper.".into()),
            }
        }
    }
}

pub(super) fn resume(c: &mut Calls<'_>, id: u32, receiver: u64, _: &[u64]) -> Result<u64, String> {
    let returning = id == js::ITERATOR_HELPER_PROTO_RETURN;
    let words = match c.vm.native_cell_mut(receiver) {
        Some(NativeCell::Object(o)) if Header::kind(o[0]) == ty::JS_ITERATOR_HELPER => o,
        _ => return Err("Expected an iterator helper receiver.".into()),
    };
    let [state, method, object, next, callback, count, inner, inner_next] = words[2..] else {
        return Err("Invalid iterator helper state.".into());
    };
    let state = state as i32;
    match state {
        EXECUTING => return Err("Iterator helper is already executing.".into()),
        COMPLETED => return arrays::iterator_result(c, None),
        START | YIELD => {}
        _ => return Err("Invalid iterator helper state.".into()),
    }
    let mut helper = Helper {
        id: method as u32,
        iter: ProtocolIterator { object, next },
        callback,
        count: dec_f64(count).ok_or("Invalid iterator helper counter.")?,
        inner: (inner != UNDEF).then_some(ProtocolIterator {
            object: inner,
            next: inner_next,
        }),
    };
    // Closing before the first next() exposes completion even to a reentrant return().
    words[2] = enc_i32(if returning && state == START {
        COMPLETED
    } else {
        EXECUTING
    });
    let outcome = if returning {
        helper.close(c)
    } else {
        helper.next(c)
    };
    let Some(NativeCell::Object(words)) = c.vm.native_cell_mut(receiver) else {
        return Err("Missing iterator helper.".into());
    };
    if matches!(outcome, Ok(Some(_))) {
        words[2] = enc_i32(YIELD);
        words[7] = enc_f64(helper.count);
        let (inner, next) = helper.inner.map_or((UNDEF, UNDEF), |i| (i.object, i.next));
        words[8] = inner;
        words[9] = next;
        c.vm.native_store(receiver);
    } else {
        words[2] = enc_i32(COMPLETED);
        words[3..].fill(UNDEF);
    }
    arrays::iterator_result(c, outcome?)
}
