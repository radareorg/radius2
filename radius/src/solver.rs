use crate::value::Value;
use crate::WideValue;
use boolector::option::{BtorOption, ModelGen, NumberFormat};
pub use boolector::SolverResult;
use boolector::{BVSolution, Btor, BV};
use std::cell::Cell;
use std::cmp::Ordering;
use std::sync::Arc;

const EVAL_MAX: usize = 256;

pub type BitVec = BV<Arc<Btor>>;

/// Why a query could not deliver a complete result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Incomplete {
    UnsupportedEsil,
    RegisterIo,
    Unknown,
    Limit,
    Width(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryError {
    Unsat,
    Incomplete(Incomplete),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Enumeration<T = u64> {
    pub values: Vec<T>,
    /// None means no further values exist. An empty complete set is unsatisfiable.
    pub incomplete: Option<Incomplete>,
}

struct Query<'a> {
    btor: &'a Btor,
    restore: Option<ModelGen>,
}

impl Drop for Query<'_> {
    fn drop(&mut self) {
        self.btor.pop(1);
        if let Some(mode) = self.restore.take() {
            self.btor.set_opt(BtorOption::ModelGen(mode));
        }
    }
}

// A shallow clone shares native levels. Only the last owner releases a level.
#[derive(Debug)]
struct NativeFrame {
    btor: Arc<Btor>,
    previous_failure: Option<QueryError>,
}

impl Drop for NativeFrame {
    fn drop(&mut self) {
        self.btor.pop(1);
    }
}

#[derive(Debug, Clone)]
pub struct Solver {
    pub btor: Arc<Btor>,
    pub assertions: Vec<BitVec>,
    pub indexes: Vec<usize>,
    frames: Vec<Arc<NativeFrame>>,
    pub eval_max: usize,
    // Preserve the first failure across legacy execution helpers with scalar return types.
    failure: Cell<Option<QueryError>>,
}

impl Default for Solver {
    fn default() -> Self {
        Self::new(EVAL_MAX)
    }
}

impl Solver {
    pub fn new(eval_max: usize) -> Self {
        let btor = Arc::new(Btor::new());
        btor.set_opt(BtorOption::ModelGen(ModelGen::Disabled));
        btor.set_opt(BtorOption::Incremental(true));
        btor.set_opt(BtorOption::OutputNumberFormat(NumberFormat::Hexadecimal));

        Solver {
            btor,
            assertions: Vec::with_capacity(256),
            indexes: Vec::with_capacity(256),
            frames: Vec::new(),
            eval_max,
            failure: Cell::new(None),
        }
    }

    /// Configure each native SAT call. Clones sharing a Btor share this setting.
    pub fn set_timeout(&self, timeout: Option<std::time::Duration>) {
        self.btor.set_opt(BtorOption::SolverTimeout(timeout));
    }

    pub fn duplicate(&self) -> Self {
        let btor = Arc::new(self.btor.duplicate());

        Solver {
            frames: self
                .frames
                .iter()
                .map(|frame| {
                    Arc::new(NativeFrame {
                        btor: btor.clone(),
                        previous_failure: frame.previous_failure,
                    })
                })
                .collect(),
            assertions: self
                .assertions
                .iter()
                .map(|a| {
                    Btor::get_matching_bv(btor.clone(), a)
                        .expect("duplicated context must contain every asserted node")
                })
                .collect(),
            btor,
            indexes: self.indexes.clone(),
            eval_max: self.eval_max,
            failure: self.failure.clone(),
        }
    }

    pub fn apply_assertions(&self) {
        for assertion in &self.assertions {
            assertion.assert();
        }
    }

    #[inline]
    pub fn bv(&self, s: &str, n: u32) -> BitVec {
        // check if it already exists
        BV::new(self.btor.clone(), n, Some(s))
    }

    #[inline]
    pub fn bvv(&self, v: u64, n: u32) -> BitVec {
        BV::from_u64(self.btor.clone(), v, n)
    }

    /// Validate before calling the native constructor, which aborts on overflow.
    pub fn bv_hex(&self, hex: &str, width: u32) -> Option<BitVec> {
        let digits = hex.strip_prefix("0x").unwrap_or(hex);
        if width == 0 || digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let digits = digits.trim_start_matches('0');
        if digits.is_empty() {
            return Some(self.bvv(0, width));
        }
        let first = digits.chars().next()?.to_digit(16)?;
        let bits = (digits.len() - 1) * 4 + (32 - first.leading_zeros()) as usize;
        (bits <= width as usize).then(|| BV::from_hex_str(self.btor.clone(), digits, width))
    }

    /// Pin a full-width model before subsequent register or memory queries.
    pub fn evalcon_bytes(&mut self, bits: &BitVec) -> Option<Vec<u8>> {
        let bytes = self.solution_bytes(bits)?;
        if !bits.is_const() {
            let value = self.bv_hex(&crate::r2_api::hex_encode(&bytes), bits.get_width())?;
            self.assertions.push(bits._eq(&value));
        }
        Some(bytes)
    }

    pub fn translate(&self, bv: &BitVec) -> Option<BitVec> {
        Btor::get_matching_bv(self.btor.clone(), bv)
    }

    pub fn translate_value(&self, value: &Value) -> Value {
        match value {
            Value::Concrete(val, t) => Value::Concrete(*val, *t),
            Value::Symbolic(val, t) => Value::Symbolic(self.translate(val).unwrap(), *t),
        }
    }

    pub fn to_bv(&self, value: &Value, length: u32) -> BitVec {
        match value {
            Value::Concrete(val, _t) => self.bvv(*val, length),
            Value::Symbolic(val, _t) => {
                let szdiff = val.get_width() as i32 - length as i32;
                match szdiff.cmp(&0) {
                    Ordering::Equal => val.to_owned(),
                    Ordering::Greater => val.slice(length - 1, 0),
                    Ordering::Less => val.uext((-szdiff) as u32),
                }
            }
        }
    }

    pub fn to_sym(&self, value: &Value, length: u32) -> Value {
        Value::Symbolic(self.to_bv(value, length), value.get_taint())
    }

    pub fn conditional(&self, cond: &Value, if_val: &Value, else_val: &Value) -> Value {
        let taint = if_val.get_taint() | else_val.get_taint();
        let width = match (if_val, else_val) {
            (Value::Concrete(a, _), Value::Concrete(b, _)) if a == b => {
                return Value::Concrete(*a, taint);
            }
            (Value::Concrete(..), Value::Concrete(..)) => 64,
            (Value::Symbolic(a, _), Value::Symbolic(b, _)) => a.get_width().max(b.get_width()),
            (Value::Symbolic(v, _), _) | (_, Value::Symbolic(v, _)) => v.get_width(),
        };
        match cond {
            Value::Concrete(0, t) => else_val.with_taint(*t),
            Value::Concrete(_, t) => if_val.with_taint(*t),
            Value::Symbolic(val, t) => Value::Symbolic(
                val.redor()
                    .cond_bv(&self.to_bv(if_val, width), &self.to_bv(else_val, width)),
                taint | t,
            ),
        }
    }

    pub fn enable_model(&self, b: bool) {
        if b {
            self.btor.set_opt(BtorOption::ModelGen(ModelGen::All));
        } else {
            self.btor.set_opt(BtorOption::ModelGen(ModelGen::Disabled));
        }
    }

    fn sat(&self) -> SolverResult {
        #[cfg(test)]
        crate::benchmark::SAT.update(|n| n + 1);
        self.btor.sat()
    }

    fn query(&self, models: bool) -> Query<'_> {
        let restore = models.then(|| self.btor.model_gen());
        if models {
            // Boolector computes unasserted terms on demand in btor_model_get_bv_aux.
            self.btor.set_opt(BtorOption::ModelGen(ModelGen::Asserted));
        }
        self.btor.push(1);
        let scope = Query {
            btor: &self.btor,
            restore,
        };
        self.apply_assertions();
        scope
    }

    /// Query one model of the current assertions, including wide and partial values.
    pub fn model(&self, bv: &BitVec) -> Result<BVSolution, SolverResult> {
        self.with_model(|| bv.get_a_solution())
    }

    fn with_model<T>(&self, read: impl FnOnce() -> T) -> Result<T, SolverResult> {
        let _scope = self.query(true);
        match self.sat() {
            SolverResult::Sat => Ok(read()),
            other => Err(other),
        }
    }

    fn execution_model<T>(&self, read: impl FnOnce() -> T) -> Option<T> {
        match self.with_model(read) {
            Ok(model) => Some(model),
            Err(SolverResult::Unsat) => self.record(Err(QueryError::Unsat)),
            Err(_) => self.record(Err(QueryError::Incomplete(Incomplete::Unknown))),
        }
    }

    /// Read all bytes from a single consistent assignment without committing it.
    pub(crate) fn read_bytes(&self, values: &[Value]) -> Option<Vec<u8>> {
        let read = || {
            values
                .iter()
                .map(|value| match value {
                    Value::Concrete(n, _) => Some(*n as u8),
                    Value::Symbolic(bits, _) => {
                        let width = bits.get_width();
                        if width > 64 {
                            return self
                                .record(Err(QueryError::Incomplete(Incomplete::Width(width))));
                        }
                        bits.get_a_solution().as_u64().map(|n| n as u8)
                    }
                })
                .collect()
        };
        if values.iter().any(Value::is_symbolic) {
            self.execution_model(read)?
        } else {
            read()
        }
    }

    fn scalar_model(&self, bv: &BitVec) -> Option<u64> {
        if bv.get_width() > 64 {
            return self.record(Err(QueryError::Incomplete(Incomplete::Width(
                bv.get_width(),
            ))));
        }
        self.execution_model(|| bv.get_a_solution())?.as_u64()
    }

    pub fn evaluate(&self, bv: &BitVec) -> Option<Value> {
        Some(Value::Concrete(self.scalar_model(bv)?, 0))
    }

    pub fn eval(&self, value: &Value) -> Option<Value> {
        match value {
            Value::Concrete(..) => Some(value.clone()),
            Value::Symbolic(bv, t) => Some(self.evaluate(bv)?.with_taint(*t)),
        }
    }

    pub fn eval_to_u64(&self, value: &Value) -> Option<u64> {
        match value {
            Value::Concrete(n, _) => Some(*n),
            Value::Symbolic(bits, _) => self.scalar_model(bits),
        }
    }

    pub fn eval_to_bv(&mut self, value: &Value) -> Option<BitVec> {
        match value {
            Value::Concrete(val, _t) => Some(self.bvv(*val, 64)),
            Value::Symbolic(bv, _) => {
                Some(BV::from_binary_str(self.btor.clone(), &self.solution(bv)?))
            }
        }
    }

    pub fn evalcon_to_u64(&mut self, value: &Value) -> Option<u64> {
        match value {
            Value::Concrete(val, _t) => Some(*val),
            Value::Symbolic(bv, _t) => self.evalcon(bv),
        }
    }

    /// Clones share native assertions until the last owner pops or drops.
    /// Use duplicate() for independent native scopes.
    #[inline]
    pub fn push(&mut self) {
        self.indexes.push(self.assertions.len());
        self.btor.push(1);
        self.frames.push(Arc::new(NativeFrame {
            btor: self.btor.clone(),
            previous_failure: self.failure(),
        }));
    }

    #[inline]
    pub fn pop(&mut self) {
        let index = self.indexes.pop().expect("unmatched Solver::pop");
        let frame = self.frames.pop().expect("missing native solver frame");
        self.assertions.truncate(index);
        if self.failure() == Some(QueryError::Unsat) {
            self.failure.set(frame.previous_failure);
        }
    }

    #[inline]
    pub fn reset(&mut self) {
        while !self.indexes.is_empty() {
            self.pop();
        }
        self.assertions.clear();
        self.failure.set(None);
    }

    /// Constrain a scalar. Callers must explicitly slice wider terms.
    pub fn evalcon(&mut self, bv: &BitVec) -> Option<u64> {
        let value = self.scalar_model(bv)?;
        self.assert_bv(&bv._eq(&self.bvv(value, bv.get_width())));
        Some(value)
    }

    /// Explicitly restrict the current path to the supplied unsigned values.
    /// Empty sets and sets containing only out-of-range values are unsatisfiable.
    pub fn assert_in(&mut self, bv: &BitVec, values: &[u64]) {
        let width = bv.get_width();
        let mut allowed = self.bvv(0, 1);
        for &value in values {
            if width >= 64 || value < (1u64 << width) {
                allowed = allowed.or(&bv._eq(&self.bvv(value, width)));
            }
        }
        self.assert_bv(&allowed);
    }

    #[inline]
    pub fn assert_bv(&mut self, bv: &BitVec) {
        self.assertions.push(bv.to_owned());
    }

    #[inline]
    pub fn assert(&mut self, value: &Value) {
        let predicate = match value {
            Value::Concrete(n, _) => self.bvv(u64::from(*n != 0), 1),
            Value::Symbolic(bits, _) => bits.redor(),
        };
        self.assertions.push(predicate);
    }

    /// Check all current constraints, including assertions on the native context.
    pub fn check(&self) -> SolverResult {
        let _scope = self.query(false);
        self.sat()
    }

    /// Test an additional condition without changing the saved path constraints.
    pub fn check_with(&self, assertion: &Value) -> SolverResult {
        match assertion {
            Value::Concrete(0, _) => SolverResult::Unsat,
            Value::Concrete(..) => self.check(),
            Value::Symbolic(bits, _) => {
                let _scope = self.query(false);
                bits.redor().assert();
                self.sat()
            }
        }
    }

    /// Compatibility predicate. Use check() to distinguish unknown from unsat.
    pub fn is_sat(&self) -> bool {
        self.check() == SolverResult::Sat
    }

    pub fn check_sat(&mut self, assertion: &Value) -> bool {
        match self.check_with(assertion) {
            SolverResult::Sat => true,
            SolverResult::Unsat => false,
            SolverResult::Unknown => {
                self.record::<()>(Err(QueryError::Incomplete(Incomplete::Unknown)));
                false
            }
        }
    }

    /// Enumerate without committing any constraints. One final check distinguishes
    /// an exact fit from a truncated set, including when the limit is zero.
    pub fn enumerate(&self, bv: &BitVec) -> Enumeration {
        let width = bv.get_width();
        if width > 64 {
            return Enumeration {
                values: vec![],
                incomplete: Some(Incomplete::Width(width)),
            };
        }
        self.enumerate_with(bv, |model| {
            let n = model.as_u64()?;
            Some((n, self.bvv(n, width)))
        })
    }

    pub fn wide_constant(&self, value: &WideValue) -> BitVec {
        BV::from_hex_str(self.btor.clone(), &value.hex(), value.width())
    }

    pub fn enumerate_wide(&self, bv: &BitVec) -> Enumeration<WideValue> {
        self.enumerate_with(bv, |model| {
            let value = WideValue::from_be_bytes(
                bv.get_width(),
                &Self::bytes_from_bits(model.as_01x_str())?,
            )?;
            let constant = self.wide_constant(&value);
            Some((value, constant))
        })
    }

    fn enumerate_with<T>(
        &self,
        bv: &BitVec,
        decode: impl Fn(BVSolution) -> Option<(T, BitVec)>,
    ) -> Enumeration<T> {
        let mut values = Vec::new();
        let _scope = self.query(true);
        let incomplete = loop {
            match self.sat() {
                SolverResult::Unsat => break None,
                SolverResult::Unknown => break Some(Incomplete::Unknown),
                SolverResult::Sat if values.len() == self.eval_max => {
                    break Some(Incomplete::Limit)
                }
                SolverResult::Sat => {
                    let Some((value, constant)) = decode(bv.get_a_solution()) else {
                        break Some(Incomplete::Unknown);
                    };
                    values.push(value);
                    bv._ne(&constant).assert();
                }
            }
        };
        Enumeration { values, incomplete }
    }

    /// Compatibility API returning only the available prefix. Use enumerate for completeness.
    pub fn evaluate_many(&mut self, bv: &BitVec) -> Vec<u64> {
        self.enumerate(bv).values
    }

    // A partial address set cannot safely stand in for every possible address.
    pub(crate) fn execution_values(&self, bv: &BitVec) -> Vec<u64> {
        let result = self.enumerate(bv);
        if let Some(reason) = result.incomplete {
            self.record::<()>(Err(QueryError::Incomplete(reason)));
            return Vec::new();
        } else if result.values.is_empty() {
            self.record::<()>(Err(QueryError::Unsat));
        }
        result.values
    }

    pub fn solution(&self, bv: &BitVec) -> Option<String> {
        Some(
            self.execution_model(|| bv.get_a_solution())?
                .as_01x_str()
                .replace('x', "0"),
        )
    }

    /// Big-endian bytes with zero padding in the most significant partial byte.
    pub fn solution_bytes(&self, bv: &BitVec) -> Option<Vec<u8>> {
        let model = self.execution_model(|| bv.get_a_solution())?;
        Self::bytes_from_bits(model.as_01x_str())
    }

    pub(crate) fn bytes_from_bits(pattern: &str) -> Option<Vec<u8>> {
        pattern
            .as_bytes()
            .rchunks(8)
            .rev()
            .map(|bits| {
                bits.iter().try_fold(0u8, |byte, bit| match bit {
                    b'0' | b'x' => Some(byte << 1),
                    b'1' => Some((byte << 1) | 1),
                    _ => None,
                })
            })
            .collect()
    }

    pub fn hex_solution(&self, bv: &BitVec) -> Option<String> {
        Some(crate::r2_api::hex_encode(&self.solution_bytes(bv)?))
    }

    pub fn and_all(&self, bvs: &[BitVec]) -> BitVec {
        let mut bv = BV::from_bool(self.btor.clone(), true);
        for next_bv in bvs {
            bv = bv.and(next_bv);
        }
        bv
    }

    // this should just be called "any"
    pub fn or_all(&self, bvs: &[BitVec]) -> BitVec {
        let mut bv = BV::from_bool(self.btor.clone(), false);
        for next_bv in bvs {
            bv = bv.or(next_bv);
        }
        bv
    }

    /// Incomplete queries persist until reset. Unsat is scoped to the current path.
    pub fn failure(&self) -> Option<QueryError> {
        self.failure.get()
    }

    fn record<T>(&self, result: Result<T, QueryError>) -> Option<T> {
        if let Err(error) = &result {
            if self.failure.get().is_none() {
                self.failure.set(Some(*error));
            }
        }
        result.ok()
    }

    pub fn try_min_wide(&self, bv: &BitVec) -> Result<WideValue, QueryError> {
        self.wide_bound(bv, false)
    }

    pub fn try_max_wide(&self, bv: &BitVec) -> Result<WideValue, QueryError> {
        self.wide_bound(bv, true)
    }

    fn wide_bound(&self, bv: &BitVec, maximum: bool) -> Result<WideValue, QueryError> {
        let _scope = self.query(true);
        let unknown = QueryError::Incomplete(Incomplete::Unknown);
        let read = || {
            let bytes = Self::bytes_from_bits(bv.get_a_solution().as_01x_str()).ok_or(unknown)?;
            WideValue::from_be_bytes(bv.get_width(), &bytes).ok_or(unknown)
        };
        let mut witness = match self.sat() {
            SolverResult::Sat => read()?,
            SolverResult::Unsat => return Err(QueryError::Unsat),
            SolverResult::Unknown => return Err(unknown),
        };
        for i in (0..bv.get_width()).rev() {
            let bit = bv.slice(i, i);
            let preferred = if maximum { bit } else { bit.not() };
            if witness.bit(i) != Some(maximum) {
                preferred.assume();
                match self.sat() {
                    SolverResult::Sat => witness = read()?,
                    SolverResult::Unsat => {
                        preferred.not().assert();
                        continue;
                    }
                    SolverResult::Unknown => return Err(unknown),
                }
            }
            preferred.assert();
        }
        Ok(witness)
    }

    fn bound(&self, bv: &BitVec, maximum: bool) -> Result<u64, QueryError> {
        let width = bv.get_width();
        if width > 64 {
            return Err(QueryError::Incomplete(Incomplete::Width(width)));
        }
        let _scope = self.query(false);
        match self.sat() {
            SolverResult::Unsat => return Err(QueryError::Unsat),
            SolverResult::Unknown => return Err(QueryError::Incomplete(Incomplete::Unknown)),
            SolverResult::Sat => {}
        }
        let mut low = 0u64;
        let mut high = u64::MAX >> (64 - width);
        while low < high {
            // Split into [low, mid] and [mid + 1, high], even at u64::MAX.
            let mid = low + (high - low) / 2;
            let upper = bv.ugt(&self.bvv(mid, width));
            if maximum {
                upper.assume();
            } else {
                upper.not().assume();
            }
            let possible = match self.sat() {
                SolverResult::Sat => true,
                SolverResult::Unsat => false,
                SolverResult::Unknown => return Err(QueryError::Incomplete(Incomplete::Unknown)),
            };
            if possible == maximum {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        Ok(low)
    }

    pub fn try_max(&self, bv: &BitVec) -> Result<u64, QueryError> {
        self.bound(bv, true)
    }

    pub fn try_min(&self, bv: &BitVec) -> Result<u64, QueryError> {
        self.bound(bv, false)
    }

    /// Legacy scalar API. On failure records the reason and returns zero.
    pub fn max(&self, bv: &BitVec) -> u64 {
        self.record(self.try_max(bv)).unwrap_or_default()
    }

    /// Legacy scalar API. On failure records the reason and returns zero.
    pub fn min(&self, bv: &BitVec) -> u64 {
        self.record(self.try_min(bv)).unwrap_or_default()
    }

    pub fn max_value(&self, value: &Value) -> u64 {
        match value {
            Value::Concrete(val, _t) => *val,
            Value::Symbolic(val, _t) => self.max(val),
        }
    }

    pub fn min_value(&self, value: &Value) -> u64 {
        match value {
            Value::Concrete(val, _t) => *val,
            Value::Symbolic(val, _t) => self.min(val),
        }
    }
}

#[test]
fn model_queries_preserve_scope_width_and_taint() {
    let mut solver = Solver::default();
    let x = solver.bv("x", 8);
    solver.assert_bv(&x._eq(&solver.bvv(42, 8)));
    assert!(matches!(
        solver.eval(&Value::Symbolic(x.clone(), 7)),
        Some(Value::Concrete(42, 7))
    ));
    let wide = x.concat(&solver.bvv(u64::MAX, 64));
    assert!(solver.evaluate(&wide).is_none());
    assert_eq!(
        solver.failure(),
        Some(QueryError::Incomplete(Incomplete::Width(72)))
    );
    assert_eq!(solver.hex_solution(&wide).unwrap(), "2affffffffffffffff");
    solver.push();
    solver.assert_bv(&x._eq(&solver.bvv(0, 8)));
    assert!(matches!(solver.model(&x), Err(SolverResult::Unsat)));
    solver.pop();
    assert_eq!(solver.solution_bytes(&x), Some(vec![42]));
}

#[test]
fn scoped_queries_restore_native_and_saved_constraints() {
    let mut solver = Solver::default();
    let x = solver.bv("scoped", 8);
    solver
        .btor
        .set_opt(BtorOption::ModelGen(ModelGen::Asserted));
    solver.push();
    x._eq(&solver.bvv(7, 8)).assert();
    solver.push();
    solver.assert_bv(&x._eq(&solver.bvv(3, 8)));
    assert_eq!(
        solver.check_with(&Value::Concrete(1, 0)),
        SolverResult::Unsat
    );
    assert!(matches!(solver.model(&x), Err(SolverResult::Unsat)));
    assert!(matches!(solver.btor.model_gen(), ModelGen::Asserted));
    solver.reset();
    assert!(solver.indexes.is_empty());
    assert_eq!(
        solver.check_with(&Value::Symbolic(x._eq(&solver.bvv(3, 8)), 0)),
        SolverResult::Sat
    );
    assert!(solver.assertions.is_empty());
    assert_eq!(
        solver.check_with(&Value::Symbolic(x._eq(&solver.bvv(7, 8)), 0)),
        SolverResult::Sat
    );
}

#[test]
fn enumeration_is_bounded_and_only_assert_in_commits() {
    let mut solver = Solver::new(0);
    let x = solver.bv("small", 2);
    for limit in [0, 2, 4, 5] {
        solver.eval_max = limit;
        let result = solver.enumerate(&x);
        assert_eq!(result.incomplete, (limit < 4).then_some(Incomplete::Limit));
        let mut values = result.values;
        values.sort_unstable();
        values.dedup();
        assert_eq!(values.len(), limit.min(4));
        assert!(solver.assertions.is_empty());
    }
    solver.eval_max = 2;
    let subset = solver.evaluate_many(&x);
    solver.eval_max = 4;
    assert_eq!(solver.enumerate(&x).values.len(), 4);
    solver.push();
    solver.assert_in(&x, &subset);
    let restricted = solver.enumerate(&x);
    assert_eq!(restricted.values.len(), 2);
    assert!(restricted.values.iter().all(|v| subset.contains(v)));
    solver.pop();
    solver.assert_in(&x, &[1, 4]);
    assert_eq!(solver.enumerate(&x).values, [1]);
    solver.assert_in(&x, &[]);
    solver.eval_max = 0;
    assert_eq!(
        solver.enumerate(&x),
        Enumeration {
            values: vec![],
            incomplete: None
        }
    );
}

#[test]
fn bounds_cover_unsigned_extremes_and_report_failures() {
    let mut solver = Solver::default();
    let x = solver.bv("bounded", 64);
    assert_eq!(solver.try_min(&x), Ok(0));
    assert_eq!(solver.try_max(&x), Ok(u64::MAX));
    solver.assert_in(&x, &[9, 17, 222]);
    assert_eq!(solver.try_min(&x), Ok(9));
    assert_eq!(solver.try_max(&x), Ok(222));
    solver.assert_in(&x, &[]);
    assert_eq!(solver.try_max(&x), Err(QueryError::Unsat));
    let wide = solver.bv("wide", 128);
    assert_eq!(
        solver.try_min(&wide),
        Err(QueryError::Incomplete(Incomplete::Width(128)))
    );
}

#[test]
fn cloned_scopes_release_native_levels_once() {
    let mut solver = Solver::default();
    let x = solver.bv("shared", 8);
    solver.push();
    x._eq(&solver.bvv(7, 8)).assert();
    let sibling = solver.clone();
    let mut independent = solver.duplicate();
    independent.pop();
    let other = independent.translate(&x).unwrap();
    assert_eq!(independent.try_min(&other), Ok(0));
    solver.pop();
    assert_eq!(sibling.try_min(&x), Ok(7));
    drop(sibling);
    assert_eq!(solver.try_min(&x), Ok(0));

    solver.push();
    solver.assert_bv(&solver.bvv(0, 1));
    assert!(solver.evaluate(&x).is_none());
    assert_eq!(solver.failure(), Some(QueryError::Unsat));
    let mut sibling = solver.clone();
    solver.pop();
    sibling.pop();
    assert_eq!(solver.failure(), None);
    assert_eq!(sibling.check(), SolverResult::Sat);
}

#[test]
fn scoped_models_evaluate_unasserted_terms_on_demand() {
    let mut solver = Solver::default();
    let x = solver.bv("assigned", 8);
    let y = solver.bv("free", 8);
    let sum = x.add(&y);
    solver.assert_bv(&x._eq(&solver.bvv(7, 8)));
    solver.enable_model(true);
    let (a, b) = solver
        .with_model(|| {
            (
                y.get_a_solution().as_u64().unwrap(),
                sum.get_a_solution().as_u64().unwrap(),
            )
        })
        .unwrap();
    assert_eq!(b, (a + 7) & 255);
    assert!(matches!(solver.btor.model_gen(), ModelGen::All));
    solver.assert_bv(&y._eq(&solver.bvv(255, 8)));
    assert_eq!(solver.evaluate(&sum), Some(Value::Concrete(6, 0)));
}

#[test]
fn multi_bit_conditions_use_nonzero_truth_consistently() {
    use crate::vc;
    let mut s = Solver::default();
    let x = s.bv("condition", 8);
    let cond = Value::Symbolic(x.clone(), 4);
    let choice = s.conditional(&cond, &vc(9), &vc(3));
    assert_eq!(choice.get_taint(), 4);
    for n in [0, 1, 2, 128, 255] {
        s.push();
        s.assert_bv(&x._eq(&s.bvv(n, 8)));
        let expected = s.conditional(&vc(n), &vc(9), &vc(3));
        assert_eq!(s.eval_to_u64(&choice), expected.as_u64());
        let status = if n == 0 {
            SolverResult::Unsat
        } else {
            SolverResult::Sat
        };
        assert_eq!(s.check_with(&cond), status);
        s.assert(&cond);
        assert_eq!(s.check(), status);
        s.pop();
    }
}
