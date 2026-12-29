//! `ps_2_0` pixel shaders reading two constant registers in one instruction.
//!
//! Shader model 2.0 lets an instruction read one constant register (one read port). Windows'
//! Direct3D 9 refuses such a shader (`CreatePixelShader`: `D3DERR_INVALIDCALL`), DXVK and Wine
//! take it. nGlide makes some (`add r7, c6, -c0.wwww`, the `1 - constant alpha` factor of
//! `grColorCombine`): its draws had no pixel shader on Windows, the texture multiplied by the
//! vertex color (Arctic Thunder's Swiss Alps: a yellow and green sky).
//!
//! [`split`] loads one of the two constants into the instruction's destination first:
//! `mov r7, c6` / `add r7, r7, -c0.wwww`.

const PS_2_0: u32 = 0xFFFF_0200;
const END: u32 = 0xFFFF;
const COMMENT: u32 = 0xFFFE;
const OP_DCL: u32 = 31;
const OP_DEF: u32 = 81;
/// `mov`, two parameters.
const MOV: u32 = 0x0200_0001;
const TEMP: u32 = 0;
const CONSTANT: u32 = 2;
/// A parameter's bit 31, a source's swizzle `xyzw`, its relative addressing bit.
const PARAMETER: u32 = 0x8000_0000;
const SWIZZLE_XYZW: u32 = 0x00E4_0000;
const RELATIVE: u32 = 0x2000;
/// The bits naming a register: its type (28-30, 11-12) and number.
const REGISTER: u32 = 0x7000_1FFF;
/// A destination's write mask, whole.
const MASK_XYZW: u32 = 0x000F_0000;
/// A source's swizzle and modifier.
const SOURCE_BITS: u32 = 0x0FFF_0000;

fn kind(token: u32) -> u32 {
    (token >> 28 & 7) | (token >> 8 & 0x18)
}

/// The shader's length in dwords, its end token included.
///
/// # Safety
/// `code` is a complete Direct3D 9 shader.
pub unsafe fn len(code: *const u32) -> usize {
    let mut i = 1;
    loop {
        let token = unsafe { *code.add(i) };
        i += match token & 0xFFFF {
            END => return i + 1,
            COMMENT => 1 + (token >> 16 & 0x7FFF) as usize,
            _ => 1 + (token >> 24 & 0xF) as usize,
        };
    }
}

/// The shader with every instruction reading one constant register, `None` when nothing is to
/// change or an instruction cannot be split this way (its destination not a whole temporary
/// register, or read by the instruction itself).
pub fn split(code: &[u32]) -> Option<Vec<u32>> {
    if code.first() != Some(&PS_2_0) {
        return None;
    }
    let mut out = vec![PS_2_0];
    let mut changed = false;
    let mut i = 1;
    while i < code.len() {
        let token = code[i];
        let op = token & 0xFFFF;
        if op == END {
            out.push(token);
            return changed.then_some(out);
        }
        let n = if op == COMMENT { token >> 16 & 0x7FFF } else { token >> 24 & 0xF } as usize;
        let instruction = code.get(i..i + 1 + n)?;
        i += 1 + n;
        if op == COMMENT || op == OP_DCL || op == OP_DEF || n < 3 {
            out.extend(instruction);
            continue;
        }
        let (dest, sources) = (instruction[1], &instruction[2..]);
        let mut constants: Vec<u32> = sources.iter().filter(|&&s| kind(s) == CONSTANT).map(|s| s & REGISTER).collect();
        constants.sort_unstable();
        constants.dedup();
        if constants.len() < 2 {
            out.extend(instruction);
            continue;
        }
        let register = dest & REGISTER;
        if constants.len() > 2
            || kind(dest) != TEMP
            || dest & MASK_XYZW != MASK_XYZW
            || sources.iter().any(|s| s & RELATIVE != 0 || s & REGISTER == register)
        {
            return None;
        }
        let loaded = constants[1];
        out.extend([MOV, PARAMETER | MASK_XYZW | register, PARAMETER | SWIZZLE_XYZW | loaded]);
        out.extend([token, dest]);
        out.extend(sources.iter().map(|&s| if s & REGISTER == loaded { PARAMETER | s & SOURCE_BITS | register } else { s }));
        changed = true;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `add r7, c6, -c0.wwww`, as nGlide's.
    const ADD: [u32; 4] = [0x0300_0002, 0x800F_0007, 0xA0E4_0006, 0xA1FF_0000];

    fn shader(body: &[u32]) -> Vec<u32> {
        // def c6, 1, 1, 1, 1 (its values are no instructions)
        let mut s = vec![PS_2_0, 0x0500_0051, 0xA00F_0006, 0x3F80_0000, 0x3F80_0000, 0x3F80_0000, 0x3F80_0000];
        s.extend(body);
        s.push(END);
        s
    }

    #[test]
    fn two_constants_split() {
        let fixed = split(&shader(&ADD)).unwrap();
        // mov r7, c6 / add r7, r7, -c0.wwww
        assert_eq!(fixed, shader(&[MOV, 0x800F_0007, 0xA0E4_0006, 0x0300_0002, 0x800F_0007, 0x80E4_0007, 0xA1FF_0000]));
        assert_eq!(unsafe { len(fixed.as_ptr()) }, fixed.len());
        assert_eq!(split(&fixed), None);
    }

    #[test]
    fn others_kept() {
        // the same constant twice, one constant
        assert_eq!(split(&shader(&[0x0300_0002, 0x800F_0007, 0xA0E4_0006, 0xA1FF_0006])), None);
        assert_eq!(split(&shader(&[0x0300_0002, 0x800F_0007, 0x80E4_0001, 0xA1FF_0000])), None);
        // part of a register written
        assert_eq!(split(&shader(&[0x0300_0002, 0x8007_0007, 0xA0E4_0006, 0xA1FF_0000])), None);
        // the destination read
        assert_eq!(split(&shader(&[0x0400_0004, 0x800F_0007, 0xA0E4_0006, 0xA1FF_0000, 0x80E4_0007])), None);
        // another shader model
        let mut other = shader(&ADD);
        other[0] = 0xFFFF_0300;
        assert_eq!(split(&other), None);
    }
}
