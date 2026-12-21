use std::collections::BTreeMap;

use crate::r2_api::{Endian, R2Api, STACK_SIZE, STACK_START};
use crate::shared::Shared;
use crate::solver::Solver;
use crate::value::Value;
use std::mem;

pub const READ_CACHE: usize = 256;

// one day I will make a reasonable heap impl
// today is not that day
const HEAP_START: u64 = 0x40000000;
const HEAP_SIZE: u64 = 0x040000;
const ALIGN: u64 = 16;

// i think these are different on darwin
const PROT_NONE: u64 = 0x0;
const PROT_READ: u64 = 0x1;
const PROT_WRITE: u64 = 0x2;
const PROT_EXEC: u64 = 0x4;

/// The page table and individual pages detach independently on mutation.
pub type Pages = Shared<BTreeMap<u64, Shared<Vec<Value>>>>;

impl Pages {
    pub fn insert(&mut self, address: u64, values: Vec<Value>) -> Option<Shared<Vec<Value>>> {
        BTreeMap::insert(self, address, values.into())
    }
}

/// The virtual memory of the program state
///
/// Values in Memory can be either Concrete or Symbolic
#[derive(Clone)]
pub struct Memory {
    pub solver: Solver,
    pub r2api: R2Api,

    // TODO refactor merge to make this private
    pub mem: Pages,
    heap: Heap,
    pub bits: u64,
    pub endian: Endian,
    pub segs: Vec<MemorySegment>,
    pub blank: bool,
}

pub enum Permission {
    Read,
    Write,
    Execute,
}

#[derive(Debug, Clone)]
pub struct MemorySegment {
    pub name: String,
    pub addr: u64,
    pub size: u64,
    pub read: bool,
    pub write: bool,
    pub exec: bool,
    pub init: bool,
}

impl Memory {
    /// Create a new Memory struct to hold memory values for symbolic execution
    pub fn new(r2api: &mut R2Api, btor: Solver, blank: bool) -> Memory {
        let segments = r2api.get_segments().unwrap();
        let mut segs = Vec::with_capacity(64);

        for seg in segments {
            segs.push(MemorySegment {
                name: seg.name,
                addr: seg.vaddr,
                size: seg.size,
                read: seg.perm.contains('r'),
                write: seg.perm.contains('w'),
                exec: seg.perm.contains('x'),
                init: true,
            });
        }

        let endian = r2api.info.bin.endian.as_str();

        let bin = &r2api.info.bin;
        let bits = if bin.arch == "arm" && bin.bits == 16 {
            32 // says "16" for 32 bit arm cuz thumb
        } else {
            bin.bits
        };

        Memory {
            solver: btor,
            r2api: r2api.clone(),
            mem: Pages::default(),
            heap: Heap::new(HEAP_START, HEAP_SIZE),
            bits,
            endian: Endian::from_string(endian),
            segs,
            blank,
        }
    }

    /// Allocate memory `length` bytes long. Returns the address of the allocation.
    pub fn alloc(&mut self, length: &Value) -> u64 {
        let len = length.as_u64().unwrap();
        // aligning makes some runs take much longer wtaf
        self.heap.alloc(len.next_multiple_of(ALIGN))
    }

    #[inline]
    pub fn alloc_sym(&mut self, length: &Value, solver: &mut Solver) -> Value {
        let len = solver.max_value(length);
        Value::Concrete(self.heap.alloc(len), 0)
    }

    /// Free allocated memory
    pub fn free(&mut self, addr: &Value) -> Value {
        let address = addr.as_u64().unwrap();
        if let Some(ret) = self.heap.free(address) {
            Value::Concrete(ret, addr.get_taint())
        } else {
            Value::Concrete(0, 0) // idk none of this is right
        }
    }

    #[inline]
    pub fn free_sym(&mut self, addr: &Value, solver: &mut Solver) -> Value {
        let Some(address) = solver.evalcon_to_u64(addr) else {
            return Value::default();
        };
        self.free(&Value::Concrete(address, 0))
    }

    /// Check the permissions `perm` (r/w/x) of the memory at `addr`
    #[inline]
    pub fn check_permission(&self, addr: u64, length: u64, perm: char) -> bool {
        for seg in &self.segs {
            // Use checked arithmetic to prevent overflow
            let addr_end = match addr.checked_add(length) {
                Some(end) => end,
                None => return false, // Address range overflows, not valid
            };

            let seg_end = match seg.addr.checked_add(seg.size) {
                Some(end) => end,
                None => continue, // Segment range overflows, skip this segment
            };

            if addr >= seg.addr && addr_end <= seg_end {
                match perm {
                    'r' => return seg.read,
                    'w' => return seg.write,
                    'x' => return seg.exec,
                    'i' => return seg.init,
                    _ => return false, // uhhh shouldnt happen
                }
            }
        }

        false
    }

    pub fn add_segment(&mut self, name: &str, addr: u64, size: u64, perms: &str) {
        self.segs.push(MemorySegment {
            name: name.to_owned(),
            addr,
            size,
            read: perms.contains('r'),
            write: perms.contains('w'),
            exec: perms.contains('x'),
            init: perms.contains('i'),
        });
        // zero mem for new segment
        self.r2api.cmd(&format!("w0 {} @ {}", size, addr)).unwrap();
    }

    pub fn add_heap(&mut self) {
        self.mem
            .insert(HEAP_START, vec![Value::Concrete(0, 0); READ_CACHE]);
        self.add_segment("heap", HEAP_START, HEAP_SIZE, "rw--");
    }

    pub fn add_stack(&mut self) {
        self.add_segment("stack", STACK_START, STACK_SIZE, "rw--");
    }

    // its hard to overstate how much all of this sucks
    pub fn add_std_streams(&mut self) {
        let mut fd = 0;
        let stds = ["stdin", "stdout", "stderr"];
        for std in &stds {
            let mut addr = self.r2api.get_address(&("obj.".to_owned() + std)).unwrap();
            let mut offset = 112; // linux
            if addr == 0 {
                addr = self
                    .r2api
                    .get_address(&("reloc.__".to_owned() + std + "p"))
                    .unwrap();
                offset = 18; // macos, this is jank af
            }

            if addr != 0 {
                // from libc.rs should be in a common place
                let file_struct = self.alloc(&Value::Concrete(216, 0));
                self.write_value(file_struct + offset, &Value::Concrete(fd, 0), 4);
                self.write_value(
                    addr,
                    &Value::Concrete(file_struct, 0),
                    (self.bits / 8) as usize,
                );
                fd += 1;
            }
        }

        // Also put the macos canary here idk. this 100% sucks
        let stk_chk = self.r2api.get_address("reloc.__stack_chk_guard").unwrap();
        if stk_chk != 0 {
            let chk_value_addr = self.heap.alloc(8);
            self.write_value(
                chk_value_addr,
                &(Value::Symbolic(self.solver.bv("stack_canary", 64), 0)),
                (self.bits / 8) as usize,
            );
        }
    }

    pub fn brk(&mut self, address: u64) -> u64 {
        // check if this address is already mapped
        let avail = !self.check_permission(address, 1, 'i');

        for seg in &mut self.segs {
            if seg.name == ".data" {
                if avail {
                    // set size and return new break
                    seg.size = address - seg.addr;
                    return address;
                } else {
                    // return previous break
                    return seg.addr + seg.size;
                }
            }
        }
        0
    }

    pub fn sbrk(&mut self, inc: u64) -> u64 {
        for seg in &mut self.segs {
            if seg.name == ".data" {
                seg.size += inc;
                return seg.addr + seg.size - inc; // returns previous
            }
        }
        -1i64 as u64
    }

    #[inline]
    pub fn read_sym(&mut self, address: &Value, len: usize, solver: &mut Solver) -> Value {
        match address {
            Value::Concrete(addr, _t) => self.read_value(*addr, len),
            Value::Symbolic(addr, t) => {
                let addrs = solver.execution_values(addr);
                let mut value = Value::Symbolic(solver.bvv(0, 64), 0);
                for a in addrs {
                    let read_val = self.read_value(a, len);
                    let bv = solver.bvv(a, addr.get_width());
                    let cond = Value::Symbolic(addr._eq(&bv), *t);
                    value = solver.conditional(&cond, &read_val, &value);
                }
                value
            }
        }
    }

    #[inline]
    pub fn write_sym(&mut self, address: &Value, value: &Value, len: usize, solver: &mut Solver) {
        match address {
            Value::Concrete(addr, _t) => self.write_value(*addr, value, len),
            Value::Symbolic(addr, t) => {
                let addrs = solver.execution_values(addr);
                for a in addrs {
                    let read_val = self.read_value(a, len);
                    let bv = solver.bvv(a, addr.get_width());
                    let cond = Value::Symbolic(addr._eq(&bv), *t);
                    let new_val = solver.conditional(&cond, value, &read_val);
                    self.write_value(a, &new_val, len);
                }
            }
        }
    }

    pub fn read_sym_len(
        &mut self,
        address: &Value,
        length: &Value,
        solver: &mut Solver,
    ) -> Vec<Value> {
        let len = solver.max_value(length) as usize;

        match address {
            Value::Concrete(addr, _t) => {
                let mut data = vec![Value::Concrete(0, 0); len];
                self.read(*addr, len, &mut data);
                data
            }
            Value::Symbolic(addr, t) => {
                let addrs = solver.execution_values(addr);
                if addrs.is_empty() {
                    return vec![Value::default(); len];
                }
                let mut values = Vec::with_capacity(256);
                for a in addrs {
                    let mut read_vals = vec![Value::Concrete(0, 0); len];
                    self.read(a, len, &mut read_vals);

                    let mut new_vals = vec![];
                    if values.is_empty() {
                        new_vals = read_vals;
                    } else {
                        for count in 0..len {
                            let bv = solver.bvv(a, addr.get_width());
                            let cond = Value::Symbolic(addr._eq(&bv), *t);
                            let value =
                                solver.conditional(&cond, &read_vals[count], &values[count]);

                            new_vals.push(value);
                        }
                    }
                    values = new_vals;
                }
                values
            }
        }
    }

    pub fn write_sym_len(
        &mut self,
        address: &Value,
        values: &[Value],
        length: &Value,
        solver: &mut Solver,
    ) {
        let mut len = solver.max_value(length) as usize;
        // hopefully this doesn't occur
        if len > values.len() {
            len = values.len();
        }

        let mut addrs = Vec::with_capacity(256);
        let t = address.get_taint();
        match address {
            Value::Concrete(addr, _t) => addrs.push(*addr),
            Value::Symbolic(addr, _t) => addrs.extend(solver.execution_values(addr)),
        };

        for addr in addrs {
            let mut read_vals = vec![Value::Concrete(0, 0); len];
            self.read(addr, len, &mut read_vals);

            for count in 0..len {
                let addr_val = Value::Concrete(addr, t);
                let count_val = Value::Concrete(count as u64, 0);
                let cond = address.eq(&addr_val) & count_val.ult(length);
                let value = solver.conditional(&cond, &values[count], &read_vals[count]);
                self.write(addr + count as u64, &mut [value]);
            }
        }
    }

    pub fn memmove(&mut self, dst: &Value, src: &Value, length: &Value, solver: &mut Solver) {
        let data = self.read_sym_len(src, length, solver);
        self.write_sym_len(dst, &data, length, solver);
    }

    pub fn search(
        &mut self,
        addr: &Value,
        needle: &Value,
        length: &Value,
        reverse: bool,
        solver: &mut Solver,
    ) -> Value {
        let len = solver.max_value(length) as usize;

        // concrete needle ends at null
        // symbolic is given by width
        let needlen = match needle {
            Value::Concrete(val, _t) => {
                let mut mask = 0xff;
                let mut l = 1;
                for i in 1..9 {
                    if mask & val != 0 {
                        l = i;
                    }
                    mask <<= 8;
                }
                l
            }
            Value::Symbolic(val, _t) => val.get_width() / 8,
        } as usize;

        let mut result = Value::Concrete(0, 0);
        let mut found = Value::Concrete(0, 0);

        if needlen > len {
            return result;
        }

        for pos in 0..(len - needlen) {
            // get value to test
            let pos_val = if reverse {
                addr.clone() + length.clone() - Value::Concrete(pos as u64, 0)
            } else {
                addr.clone() + Value::Concrete(pos as u64, 0)
            };
            let value = self.read_sym(&pos_val, needlen, solver);

            let pos_cond = pos_val.ult(&(addr.clone() + length.clone())) & !pos_val.ult(addr);
            let new_cond = value.eq(needle) & pos_cond & !found.clone();
            result = solver.conditional(&new_cond, &pos_val, &result);
            found = value.eq(needle) | found;

            if let Value::Concrete(res, _t) = &result {
                if *res != 0 {
                    break;
                }
            }
            if value.id(needle).as_u64().unwrap() == 1 {
                // this is weird but cuts searches on identical values
                break;
            }
        }

        result
    }

    pub fn strlen(&mut self, addr: &Value, length: &Value, solver: &mut Solver) -> Value {
        let end = self.search(addr, &Value::Concrete(0, 0), length, false, solver);
        solver.conditional(&(end.eq(&Value::Concrete(0, 0))), length, &end.sub(addr))
    }

    pub fn compare(
        &mut self,
        addr1: &Value,
        addr2: &Value,
        length: &Value,
        solver: &mut Solver,
    ) -> Value {
        let len = solver.max_value(length);
        let data1 = self.read_sym_len(addr1, &Value::Concrete(len, length.get_taint()), solver);
        let data2 = self.read_sym_len(addr2, &Value::Concrete(len, length.get_taint()), solver);

        let mut result = Value::Concrete(0, 0);

        for ind in 0..len as usize {
            let d1 = &data1[ind].uext(&Value::Concrete(8, 0));
            let d2 = &data2[ind].uext(&Value::Concrete(8, 0));

            let ind_val = Value::Concrete(ind as u64, 0);
            let len_cond = ind_val.ult(length);

            result = solver.conditional(
                &(result.eq(&Value::Concrete(0, 0)) & len_cond),
                &d1.sub(d2),
                &result,
            );

            if let Value::Concrete(res, _t) = &result {
                if *res != 0 {
                    break;
                }
            }
        }

        result
    }

    /// read a Value of `length` bytes from memory at `addr`
    pub fn read_value(&mut self, addr: u64, length: usize) -> Value {
        if length <= 32 {
            let mut data: [Value; 32] = Default::default();
            self.read(addr, length, &mut data[..length]);
            self.pack(&data[..length])
        } else {
            let mut data = vec![Value::Concrete(0, 0); length];
            self.read(addr, length, &mut data);
            self.pack(&data)
        }
    }

    /// write a Value of `length` bytes to memory at `addr`
    pub fn write_value(&mut self, addr: u64, value: &Value, length: usize) {
        if length <= 32 {
            let mut data: [Value; 32] = Default::default();
            self.unpack(value, length, &mut data[..length]);
            self.write(addr, &mut data[..length])
        } else {
            let mut data = vec![Value::Concrete(0, 0); length];
            self.unpack(value, length, &mut data);
            self.write(addr, &mut data)
        }
    }

    /// read `length` bytes from memory at `addr` into `data`
    pub fn read(&mut self, addr: u64, length: usize, data: &mut [Value]) {
        let length = length.min(data.len());
        if length == 0 {
            return;
        }
        let make_sym = self.blank && !self.check_permission(addr, length as u64, 'i');

        let size = READ_CACHE as u64;
        let mask = -1i64 as u64 ^ (size - 1);
        let not_mask = size - 1;
        let chunks = ((addr & not_mask) + length as u64).div_ceil(size);

        let mut index = 0;
        for count in 0..chunks {
            let caddr = (addr & mask).saturating_add(size.saturating_mul(count));
            let mut offset = (addr & not_mask) * (count == 0) as u64;

            let mem = if let Some(m) = self.mem.get(&caddr) {
                m
            } else if make_sym {
                let mut vals = Vec::with_capacity(READ_CACHE);
                for i in 0..size {
                    let sym_name = format!("mem_{:08x}", caddr + i);
                    vals.push(Value::Symbolic(self.solver.bv(&sym_name, 8), 0));
                }
                self.mem.entry(caddr).or_insert_with(|| vals.into())
            } else {
                let bytes = self.r2api.read(caddr, READ_CACHE).unwrap();
                let vals: Vec<Value> = bytes
                    .iter()
                    .map(|b| Value::Concrete(*b as u64, 0))
                    .collect();
                self.mem.entry(caddr).or_insert_with(|| vals.into())
            };

            while index < length && offset < size {
                data[index] = mem[offset as usize].to_owned();
                index += 1;
                offset += 1;
            }
        }
    }

    pub fn prot_to_str(&self, prot: u64) -> String {
        let mut prot_str = String::from("");

        if prot == PROT_NONE {
            return String::from("---");
        }

        if prot & PROT_READ != 0 {
            prot_str += "r";
        } else {
            prot_str += "-";
        }
        if prot & PROT_WRITE != 0 {
            prot_str += "w";
        } else {
            prot_str += "-";
        }
        if prot & PROT_EXEC != 0 {
            prot_str += "x";
        } else {
            prot_str += "-";
        }

        prot_str
    }

    pub fn read_bytes(&mut self, addr: u64, length: usize, solver: &mut Solver) -> Vec<u8> {
        let mut data = vec![Value::Concrete(0, 0); length];
        self.read(addr, length, &mut data);
        solver.push();
        let data_u8 = data
            .iter()
            .map(|d| solver.evalcon_to_u64(d).map(|n| n as u8))
            .collect::<Option<Vec<_>>>();
        solver.pop();
        data_u8.unwrap_or_default()
    }

    //read utf8 string
    pub fn read_string(&mut self, addr: u64, length: usize, solver: &mut Solver) -> String {
        String::from_utf8(self.read_bytes(addr, length, solver)).unwrap_or_default()
    }

    pub fn write_string(&mut self, addr: u64, string: &str) {
        let data = string.as_bytes();
        let mut data_value = Vec::with_capacity(string.len());
        for d in data {
            data_value.push(Value::Concrete(*d as u64, 0));
        }
        data_value.push(Value::Concrete(0, 0));
        self.write(addr, &mut data_value);
    }

    /// write `length` bytes to memory at `addr` from `data`
    pub fn write(&mut self, addr: u64, data: &mut [Value]) {
        let length = data.len();
        if length == 0 {
            return;
        }
        let size = READ_CACHE as u64;
        let mask = -1i64 as u64 ^ (size - 1);
        let not_mask = size - 1;
        let chunks = ((addr & not_mask) + length as u64).div_ceil(size);

        let mut index = 0;
        for count in 0..chunks {
            let caddr = (addr & mask).saturating_add(size.saturating_mul(count));
            let mut offset = (addr & not_mask) * (count == 0) as u64;

            let mem = if let Some(m) = self.mem.get_mut(&caddr) {
                m
            } else {
                let mut newmem = vec![Value::Concrete(0, 0); READ_CACHE];
                // dont read if we are writing all
                if !addr.is_multiple_of(size) || !length.is_multiple_of(READ_CACHE) {
                    self.read(caddr, READ_CACHE, &mut newmem);
                }
                self.mem.entry(caddr).or_insert_with(|| newmem.into())
            };

            while index < length && offset < size {
                mem[offset as usize] = mem::take(&mut data[index]);
                index += 1;
                offset += 1;
            }
        }
    }

    // this sucks, we need to properly do error handling to do this right
    // TODO make everything not suck
    pub fn handle_segfault(&self, addr: u64, length: u64, perm: char) {
        panic!(
            "addr {} length {} does not have perm \"{}\"",
            addr, length, perm
        );
    }

    // jesus this got huge
    /// Pack the bytes in `data` into a Value according to the endianness of the target
    pub fn pack(&self, data: &[Value]) -> Value {
        let length = data.len();
        let mut taint = 0;

        let reversed: Vec<Value>;
        let new_data = if self.endian == Endian::Big {
            reversed = data.iter().rev().cloned().collect();
            &reversed[..]
        } else {
            data
        };

        // if length > 64 bits use sym to cheat
        if length > 8 || new_data.iter().any(|x| x.is_symbolic()) {
            let mut sym_val = self.solver.to_bv(&new_data[0], 8);
            taint = new_data[0].get_taint();
            for datum in &new_data[1..] {
                sym_val = self.solver.to_bv(datum, 8).concat(&sym_val);
                taint |= datum.get_taint();
            }
            Value::Symbolic(sym_val, taint)
        } else {
            let mut con_val: u64 = 0;
            for (count, datum) in new_data.iter().enumerate() {
                if let Value::Concrete(val, t) = datum {
                    con_val |= (val & 0xff) << (8 * count);
                    taint |= t;
                }
            }
            Value::Concrete(con_val, taint)
        }
    }

    /// Unpack the Value into `length` bytes and store them in the `data` ref
    pub fn unpack(&self, value: &Value, length: usize, data: &mut [Value]) {
        if length == 0 {
            return;
        }

        for (index, byte) in data[..length].iter_mut().enumerate() {
            let shift = 8 * index as u32;
            *byte = match value {
                Value::Concrete(val, t) => {
                    Value::Concrete(val.checked_shr(shift).unwrap_or(0) & 0xff, *t)
                }
                Value::Symbolic(val, t) if shift < val.get_width() => {
                    let width = (val.get_width() - shift).min(8);
                    Value::Symbolic(val.slice(shift + width - 1, shift).uext(8 - width), *t)
                }
                Value::Symbolic(_, t) => Value::Concrete(0, *t),
            };
        }
        if self.endian == Endian::Big {
            data[..length].reverse();
        }
    }

    pub fn addresses(&self) -> Vec<u64> {
        self.mem.keys().cloned().collect::<Vec<u64>>()
    }

    pub fn in_memory(&self, addr: u64) -> bool {
        self.mem.contains_key(&(addr & -(READ_CACHE as i64) as u64))
    }
}

/// An extremely simple heap
#[derive(Clone)]
pub struct Heap {
    pub start: u64,
    pub size: u64,
    pub chunks: Vec<Chunk>,
}

/// A chunk within the Heap
#[derive(Clone, PartialEq)]
pub struct Chunk {
    pub addr: u64,
    pub size: u64,
}

// still a dumb af heap implementation
impl Heap {
    pub fn new(start: u64, size: u64) -> Self {
        Heap {
            start,
            size,
            chunks: vec![Chunk {
                addr: start,
                size: 0,
            }],
        }
    }

    pub fn alloc(&mut self, size: u64) -> u64 {
        let last = &self.chunks[self.chunks.len() - 1];
        let addr = last.addr + last.size;
        self.chunks.push(Chunk {
            addr,
            size, //: size + HEAP_CANARY_SIZE,
        });
        addr
    }

    pub fn free(&mut self, addr: u64) -> Option<u64> {
        let last = &self.chunks[self.chunks.len() - 1];
        if addr == last.addr {
            self.chunks.pop();
            Some(addr)
        } else if let Some(rem) = self.chunks.iter().position(|x| x.addr == addr) {
            self.chunks.remove(rem);
            Some(addr)
        } else {
            None
        }
    }
}
