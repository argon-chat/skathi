use super::*;
fn int(n: f64) -> i32 {
    (n.trunc() % 4294967296.0) as i64 as i32
}
impl Vm {
    fn cmp(&self, a: V, b: V) -> Option<std::cmp::Ordering> {
        if self.isstr(a) && self.isstr(b) {
            Some(self.text(a).encode_utf16().cmp(self.text(b).encode_utf16()))
        } else {
            self.number(a).partial_cmp(&self.number(b))
        }
    }
    fn test(&self, a: V, ty: V) -> bool {
        match ty {
            0 => false,
            1 => a == U,
            2 => a == N,
            3 => matches!(a, N | U),
            4 => matches!(a, F | T),
            5 => numeric(a),
            6 | 7 => {
                numeric(a)
                    && self.number(a).fract() == 0.
                    && if ty == 6 {
                        (i32::MIN as f64..=i32::MAX as f64).contains(&self.number(a))
                    } else {
                        (0.0..=u32::MAX as f64).contains(&self.number(a))
                    }
            }
            8 => self.isstr(a),
            11 => idx(a).is_some() && !self.isstr(a),
            12 => self.callable(a),
            13 => a != ABS,
            14 => a == ABS,
            15 => self.sequence_len(a).is_some(),
            16 => true,
            _ => false,
        }
    }
    fn type_of(&self, x: V) -> &'static str {
        match x {
            U | ABS => "undefined",
            T | F => "boolean",
            _ if self.isstr(x) => "string",
            _ if self.callable(x) => "function",
            _ if numeric(x) => "number",
            _ => "object",
        }
    }
    fn class_method(&mut self, ctor: V, key: V, fun: V, getter: bool) -> V {
        let proto = self.get(ctor, "prototype");
        let k = self.literal(key);
        if let Some(o) = self.cell_mut(proto).and_then(Cell::object_mut) {
            if getter {
                o.getters.insert(k, fun);
            } else {
                o.fields.insert(k, fun);
            }
        } else {
            return self.fail("Invalid method receiver");
        }
        fun
    }
    fn loose_eq(&self, a: V, b: V) -> bool {
        if matches!(a, U | N) || matches!(b, U | N) {
            return matches!(a, U | N) && matches!(b, U | N);
        }
        if self.type_of(a) == self.type_of(b) {
            return self.equal(a, b);
        }
        self.number(a) == self.number(b)
    }
}
macro_rules! table {
 ($m:ident,$a:ident,$b:ident,$c:ident; $($key:ident=>$body:expr),+ $(,)?)=>{
 pub(super) fn resolve(name:&str)->Result<Helper,String>{match name{
 $(stringify!($key)=>{#[allow(unused_variables)]extern "C" fn native($m:&mut Vm,$a:V,$b:V,$c:V)->V{ $body } Ok(native)},)+
 _=>Err(format!("Unsupported native import {name}")),
 }}
 }
}
table! {m,a,b,c;
 OK=> (!m.failed())as V, Catch=>m.take_exception(), Guard=>m.guard(a as usize),
 CallerMap=>m.publish_map(a as usize), SuspendMap=>m.publish_map(a as usize),
 Const=>m.literals[a as usize],
 Data=>{let literal=m.literals[a as usize];if literal!=U {literal} else {m.import(&m.prog.constants[a as usize].clone())}},
 Arg=>{m.pending.push(a);U},
 Array=>{let xs=std::mem::take(&mut m.pending);m.array(xs)},
 Object=>m.object((a!=U&&a!=N).then_some(a)),
 Closure=>{let captures=std::mem::take(&mut m.pending);m.closure(a as usize,captures)},
 Class=>{let p=m.object(None);m.set(a,"prototype",p);m.set(p,"constructor",a);a},
 Method=>m.class_method(a,b,c,false),
 Getter=>m.class_method(a,b,c,true),
 Builtin=>{let k=m.literal(a);if k=="globalThis"{m.global}else if let Some(v)=m.prop_read(m.global,&k){v}else{m.native(&k)}},
 Var=>m.vars.get(&(a as usize)).copied().unwrap_or(ABS),
 Store=>{m.vars.insert(a as usize,b);b},
 Get=>m.get(a,&m.literal(b)),
 Set=>m.set(a,&m.literal(b),c),
 Index=>m.get(a,&m.text(b)),
 Write=>m.set(a,&m.text(b),c),
 Append=>if matches!(m.cell(a), Some(Cell::List(_))) {
    m.mutate_items(a, |xs| xs.push(b)).unwrap();
    a
 } else { m.fail("Cannot append to non-array") },
 Spread=>if matches!(m.cell(a), Some(Cell::List(_))) && let Some(src) = m.sequence_snapshot(b) {
    m.mutate_items(a, |xs| xs.extend(src)).unwrap();
    a
 } else { m.fail("Expected array spread") },
 Direct=>{let args=std::mem::take(&mut m.pending);m.invoke(a as usize,&args,m.gc.managed())},
 Call=>{let args=std::mem::take(&mut m.pending);m.dispatch_inner(a,b,&args,U,m.gc.managed())},
 CallList=>if let Some(args)=m.sequence_snapshot(c){m.dispatch_inner(a,b,&args,U,m.gc.managed())}else{m.fail("Expected argument array")},
 Construct=>{let args=std::mem::take(&mut m.pending);m.dispatch_inner(a,U,&args,if b==U{a}else{b},m.gc.managed())},
 CheckInitialized=>if a==ABS{m.fail("Read before initialization")}else{a},
 RequireObjectCoercible=>if matches!(a,U|N){m.fail("Expected non-null value")}else{a},
 Throw=>m.raise(a), Await=>{m.suspended=Some((a,b as usize,c as usize));U},
 Equal=>m.equal(a,b) as V,
 Truthy=>m.truth(a) as V,
 StrictEq=>boolean(m.equal(a,b)),
 Eq=>boolean(m.loose_eq(a,b)),
 Less=>boolean(m.cmp(a,b).is_some_and(|x|x.is_lt())),
 Greater=>boolean(m.cmp(a,b).is_some_and(|x|x.is_gt())),
 LessEq=>boolean(m.cmp(a,b).is_some_and(|x|x.is_le())),
 GreaterEq=>boolean(m.cmp(a,b).is_some_and(|x|x.is_ge())),
 LogicalNot=>boolean(!m.truth(a)),ToBoolean=>boolean(m.truth(a)),
 ToNumber=>num(m.number(a)),ToString=>m.string_value(a),TypeOf=>m.string(m.type_of(a).into()),
 TypeTest=>boolean(m.test(a,b)),
 Add=>if m.isstr(a)||m.isstr(b)||m.sequence_len(a).is_some()||m.sequence_len(b).is_some(){m.string(m.text(a)+&m.text(b))}else{num(m.number(a)+m.number(b))},
 Sub=>num(m.number(a)-m.number(b)),Mul=>num(m.number(a)*m.number(b)),Div=>num(m.number(a)/m.number(b)),
 Mod=>num(m.number(a)%m.number(b)),Pow=>num(m.number(a).powf(m.number(b))),
 Negate=>num(-m.number(a)),Increment=>num(m.number(a)+1.),Decrement=>num(m.number(a)-1.),
 BitAnd=>num((int(m.number(a))&int(m.number(b)))as f64),BitOr=>num((int(m.number(a))|int(m.number(b)))as f64),BitXor=>num((int(m.number(a))^int(m.number(b)))as f64),
 BitNot=>num((!int(m.number(a)))as f64),
 LShift=>num(int(m.number(a)).wrapping_shl(int(m.number(b))as u32)as f64),RShift=>num(int(m.number(a)).wrapping_shr(int(m.number(b))as u32)as f64),
 URShift=>num((int(m.number(a))as u32).wrapping_shr(int(m.number(b))as u32)as f64),
 Concat=>{let xs=std::mem::take(&mut m.pending);m.string(xs.iter().map(|&v|m.text(v)).collect())},
 InstanceOf=>{let proto=m.get(b,"prototype");let mut value=a;
 for _ in 0..64{if let Some(p)=m.cell(value).and_then(Cell::object).and_then(|o|o.proto){if p==proto{return T}value=p}else{break}}
 F},
 Iterator=>if m.sequence_len(a).is_some(){m.sequence_iterator(a,"values")}else{let iter=m.get(a,"\0s0");m.call(iter,a,&[])},
 Resume=>{let Some(v)=m.iterator_next(a)else{let f=m.get(a,"next");let rec=m.call(f,a,&[]);let done=m.get(rec,"done");let value=m.get(rec,"value");return m.array(vec![done,value])};
 m.array(vec![boolean(v.is_none()),v.unwrap_or(U)])},
 At=>m.sequence_item(a,b as usize).unwrap_or(U),
}
