//! Prints structure layouts from the DWARF debug data of the game's relocatable ELF.
//!
//! Only names, offsets and types of data structures are printed, to check the archive layout
//! read from the bytes. No code, disassembly or decompiled output is produced.

#![expect(
    non_upper_case_globals,
    reason = "gimli keeps the DWARF spec's mixed-case constant names, matched here as patterns"
)]

use std::{collections::BTreeSet, io::Write, rc::Rc};

use anyhow::{Context, Result};
use gimli::{
    AttributeValue, DW_AT_bit_offset, DW_AT_bit_size, DW_AT_byte_size, DW_AT_count,
    DW_AT_data_member_location, DW_AT_name, DW_AT_type, DW_AT_upper_bound, DW_TAG_array_type,
    DW_TAG_class_type, DW_TAG_const_type, DW_TAG_enumeration_type, DW_TAG_enumerator,
    DW_TAG_member, DW_TAG_pointer_type, DW_TAG_structure_type, DW_TAG_subrange_type,
    DW_TAG_subroutine_type, DW_TAG_typedef, DW_TAG_union_type, DW_TAG_volatile_type, Dwarf,
    EndianSlice, Reader, ReaderOffset, Relocate, RelocateReader, RunTimeEndian, SectionId, Unit,
    UnitOffset,
};
use object::{Endianness, Object, ObjectSection, RelocationMap, read::elf::ElfFile32};

/// How deep type names are followed through pointers, arrays and typedefs.
const MAX_TYPE_DEPTH: u8 = 8;
/// The DWARF operation that adds a constant to the structure's address.
const DW_OP_PLUS_UCONST: u8 = 0x23;

type DwarfReader<'a> = RelocateReader<EndianSlice<'a, RunTimeEndian>, Relocations>;

/// The relocations of one DWARF section, applied to offsets read from it.
#[derive(Debug, Clone)]
struct Relocations(Rc<RelocationMap>);

impl Relocate for Relocations {
    fn relocate_address(&self, offset: usize, value: u64) -> gimli::Result<u64> {
        Ok(self.0.relocate(offset as u64, value))
    }

    fn relocate_offset(&self, offset: usize, value: usize) -> gimli::Result<usize> {
        <usize as ReaderOffset>::from_u64(self.0.relocate(offset as u64, value as u64))
    }
}

/// Writes the ELF section list, then every named structure, union and enumeration whose name
/// starts with one of `prefixes`, each once.
///
/// # Errors
///
/// Fails when the ELF or its DWARF data cannot be parsed, or the output cannot be written.
pub fn dump_layouts(elf_bytes: &[u8], prefixes: &[&str], out: &mut impl Write) -> Result<()> {
    let elf = ElfFile32::<Endianness>::parse(elf_bytes).context("parsing the ELF")?;
    writeln!(out, "# sections: name, size, relocations")?;
    for section in elf.sections() {
        let name = section.name().unwrap_or("?");
        let relocations = section.relocations().count();
        writeln!(out, "{name}\t{}\t{relocations}", section.size())?;
    }

    let endian = if elf.is_little_endian() {
        RunTimeEndian::Little
    } else {
        RunTimeEndian::Big
    };
    let dwarf = Dwarf::load(|id| load_section(&elf, id, endian))?;
    let mut seen = BTreeSet::new();
    let mut headers = dwarf.units();
    while let Some(header) = headers.next()? {
        let unit = dwarf.unit(header)?;
        let mut cursor = unit.entries();
        while let Some(entry) = cursor.next_dfs()? {
            let tag = entry.tag();
            let is_aggregate = [
                DW_TAG_structure_type,
                DW_TAG_class_type,
                DW_TAG_union_type,
                DW_TAG_enumeration_type,
            ]
            .contains(&tag);
            if !is_aggregate || !entry.has_children() {
                continue;
            }
            let Some(name) = entry_name(&dwarf, &unit, entry.attr_value(DW_AT_name))? else {
                continue;
            };
            if !prefixes.iter().any(|prefix| name.starts_with(prefix)) || !seen.insert(name) {
                continue;
            }
            write_layout(&dwarf, &unit, entry.offset(), out)?;
        }
    }
    Ok(())
}

fn load_section<'a>(
    elf: &ElfFile32<'a, Endianness>,
    id: SectionId,
    endian: RunTimeEndian,
) -> Result<DwarfReader<'a>> {
    let (data, relocations) = match elf.section_by_name(id.name()) {
        Some(section) => (section.data()?, section.relocation_map()?),
        None => (&[][..], RelocationMap::default()),
    };
    Ok(RelocateReader::new(
        EndianSlice::new(data, endian),
        Relocations(Rc::new(relocations)),
    ))
}

fn entry_name(
    dwarf: &Dwarf<DwarfReader<'_>>,
    unit: &Unit<DwarfReader<'_>>,
    value: Option<AttributeValue<DwarfReader<'_>>>,
) -> Result<Option<String>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let name = dwarf.attr_string(unit, value)?;
    Ok(Some(name.to_string_lossy()?.into_owned()))
}

fn write_layout(
    dwarf: &Dwarf<DwarfReader<'_>>,
    unit: &Unit<DwarfReader<'_>>,
    offset: UnitOffset,
    out: &mut impl Write,
) -> Result<()> {
    let mut tree = unit.entries_tree(Some(offset))?;
    let root = tree.root()?;
    let entry = root.entry();
    let kind = match entry.tag() {
        DW_TAG_union_type => "union",
        DW_TAG_enumeration_type => "enum",
        _ => "struct",
    };
    let name = entry_name(dwarf, unit, entry.attr_value(DW_AT_name))?.unwrap_or_default();
    let size = entry
        .attr_value(DW_AT_byte_size)
        .and_then(|value| value.udata_value());
    writeln!(out, "\n{kind} {name} (size {})", optional(size))?;

    let mut children = root.children();
    while let Some(child) = children.next()? {
        let member = child.entry();
        let member_name =
            entry_name(dwarf, unit, member.attr_value(DW_AT_name))?.unwrap_or_default();
        match member.tag() {
            DW_TAG_member => {
                let location = member_location(member.attr_value(DW_AT_data_member_location))?;
                let type_name = match member.attr_value(DW_AT_type) {
                    Some(AttributeValue::UnitRef(type_offset)) => {
                        describe_type(dwarf, unit, type_offset, 0)?
                    }
                    _ => "?".to_owned(),
                };
                let bits = match (
                    member.attr_value(DW_AT_bit_offset),
                    member.attr_value(DW_AT_bit_size),
                ) {
                    (Some(bit_offset), Some(bit_size)) => format!(
                        " bits(offset {}, size {})",
                        optional(bit_offset.udata_value()),
                        optional(bit_size.udata_value())
                    ),
                    _ => String::new(),
                };
                writeln!(
                    out,
                    "  +{:<6} {member_name}: {type_name}{bits}",
                    optional_hex(location)
                )?;
            }
            DW_TAG_enumerator => {
                let value = member
                    .attr_value(gimli::DW_AT_const_value)
                    .and_then(|value| value.sdata_value());
                writeln!(out, "  {member_name} = {}", optional(value))?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Reads a member offset, stored either as a constant or, in older DWARF, as a one-operation
/// location expression.
fn member_location(value: Option<AttributeValue<DwarfReader<'_>>>) -> Result<Option<u64>> {
    let bytes = match value {
        None => return Ok(None),
        Some(AttributeValue::Exprloc(expression)) => expression.0.to_slice()?.into_owned(),
        Some(AttributeValue::Block(block)) => block.to_slice()?.into_owned(),
        Some(other) => return Ok(other.udata_value()),
    };
    match bytes.split_first() {
        Some((&DW_OP_PLUS_UCONST, operand)) => Ok(Some(read_uleb128(operand))),
        _ => Ok(None),
    }
}

fn read_uleb128(bytes: &[u8]) -> u64 {
    let mut value = 0_u64;
    for (index, byte) in bytes.iter().enumerate().take(10) {
        value |= u64::from(byte & 0x7f) << (7 * index);
        if byte & 0x80 == 0 {
            break;
        }
    }
    value
}

fn describe_type(
    dwarf: &Dwarf<DwarfReader<'_>>,
    unit: &Unit<DwarfReader<'_>>,
    offset: UnitOffset,
    depth: u8,
) -> Result<String> {
    if depth > MAX_TYPE_DEPTH {
        return Ok("...".to_owned());
    }
    let entry = unit.entry(offset)?;
    let name = entry_name(dwarf, unit, entry.attr_value(DW_AT_name))?;
    let inner = match entry.attr_value(DW_AT_type) {
        Some(AttributeValue::UnitRef(inner)) => Some(describe_type(dwarf, unit, inner, depth + 1)?),
        _ => None,
    };
    let inner_or_void = inner.unwrap_or_else(|| "void".to_owned());
    let description = match entry.tag() {
        DW_TAG_pointer_type => format!("{inner_or_void}*"),
        DW_TAG_const_type => format!("const {inner_or_void}"),
        DW_TAG_volatile_type => format!("volatile {inner_or_void}"),
        DW_TAG_subroutine_type => format!("fn() -> {inner_or_void}"),
        DW_TAG_array_type => format!("{inner_or_void}{}", array_bounds(unit, offset)?),
        DW_TAG_structure_type | DW_TAG_class_type => {
            format!("struct {}", name.unwrap_or_else(|| "<anon>".to_owned()))
        }
        DW_TAG_union_type => format!("union {}", name.unwrap_or_else(|| "<anon>".to_owned())),
        DW_TAG_enumeration_type => {
            format!("enum {}", name.unwrap_or_else(|| "<anon>".to_owned()))
        }
        DW_TAG_typedef => name.unwrap_or_else(|| "<typedef>".to_owned()),
        _ => name.unwrap_or_else(|| format!("<{}>", entry.tag())),
    };
    Ok(description)
}

fn array_bounds(unit: &Unit<DwarfReader<'_>>, offset: UnitOffset) -> Result<String> {
    let mut tree = unit.entries_tree(Some(offset))?;
    let mut children = tree.root()?.children();
    let mut bounds = String::new();
    while let Some(child) = children.next()? {
        let entry = child.entry();
        if entry.tag() != DW_TAG_subrange_type {
            continue;
        }
        let count = entry
            .attr_value(DW_AT_count)
            .and_then(|value| value.udata_value())
            .or_else(|| {
                entry
                    .attr_value(DW_AT_upper_bound)
                    .and_then(|value| value.udata_value())
                    .map(|upper| upper + 1)
            });
        bounds.push_str(&format!("[{}]", optional(count)));
    }
    Ok(bounds)
}

fn optional(value: Option<impl ToString>) -> String {
    value.map_or_else(|| "?".to_owned(), |value| value.to_string())
}

fn optional_hex(value: Option<u64>) -> String {
    value.map_or_else(|| "?".to_owned(), |value| format!("{value:#x}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_read_uleb128_multi_byte_decodes_value() {
        assert_eq!(read_uleb128(&[0xe5, 0x8e, 0x26]), 624_485);
    }

    #[test]
    fn test_member_location_plus_uconst_block_reads_offset() {
        let bytes = [DW_OP_PLUS_UCONST, 0xc8, 0x01];
        let block = RelocateReader::new(
            EndianSlice::new(&bytes[..], RunTimeEndian::Big),
            Relocations(Rc::new(RelocationMap::default())),
        );
        let location = member_location(Some(AttributeValue::Block(block)));
        assert_eq!(location.ok().flatten(), Some(200));
    }
}
