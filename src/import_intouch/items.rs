//! Item names of the I/O servers InTouch reads through, turned into Voltrus
//! addresses.

/// A Siemens S7 item as a Voltrus S7 tag address and data type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct S7Item {
    /// `DB10.DBD4`, `DB1.DBX0.3`, `MW20`, `I0.1`, ...
    pub address: String,
    /// `bool`, `byte`, `word`, `int`, `dword`, `dint` or `real`.
    pub data_type: &'static str,
}

impl S7Item {
    pub fn is_bit(&self) -> bool {
        self.data_type == "bool"
    }
}

/// Why an item could not be imported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemError {
    /// A text item (`STRING`, `CHAR` arrays, date/time); Voltrus tags are numeric.
    Text,
    /// A syntax the importer does not read.
    Unsupported,
}

/// Parse an S7 DAServer / SIDirect item: `DB10,REAL4`, `DB1,X0.3`, `DB5,INT2`,
/// `DB5,W2`, `DB5,DINT8`, `DB5,D8`, `DB5,B1`, `M10.2`, `MW20`, `MD4`, `I0.1`,
/// `IW64`, `Q4.0`, `QW80` (German `E`/`A` for inputs and outputs too).
/// Case and spaces do not matter.
pub fn parse_s7(item: &str) -> Result<S7Item, ItemError> {
    let s: String = item
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_uppercase();
    if s.is_empty() {
        return Err(ItemError::Unsupported);
    }
    if let Some(rest) = s.strip_prefix("DB")
        && let Some((db, field)) = rest.split_once(',')
    {
        let db: u16 = db.parse().map_err(|_| ItemError::Unsupported)?;
        return db_field(db, field);
    }
    area_field(&s)
}

/// Split `REAL12` into `("REAL", "12")`; the rest after the digits (`.3`)
/// stays with the number.
fn split_type(field: &str) -> (&str, &str) {
    let at = field
        .find(|c: char| c.is_ascii_digit())
        .unwrap_or(field.len());
    field.split_at(at)
}

fn byte_offset(text: &str) -> Result<u16, ItemError> {
    text.parse().map_err(|_| ItemError::Unsupported)
}

fn bit_offset(text: &str) -> Result<(u16, u8), ItemError> {
    let (byte, bit) = text.split_once('.').ok_or(ItemError::Unsupported)?;
    let bit: u8 = bit.parse().map_err(|_| ItemError::Unsupported)?;
    if bit > 7 {
        return Err(ItemError::Unsupported);
    }
    Ok((byte_offset(byte)?, bit))
}

fn db_field(db: u16, field: &str) -> Result<S7Item, ItemError> {
    let (kind, rest) = split_type(field);
    let item = |prefix: &str, offset: u16, data_type: &'static str| S7Item {
        address: format!("DB{db}.DB{prefix}{offset}"),
        data_type,
    };
    match kind {
        "X" => {
            let (byte, bit) = bit_offset(rest)?;
            Ok(S7Item {
                address: format!("DB{db}.DBX{byte}.{bit}"),
                data_type: "bool",
            })
        }
        "B" | "BYTE" => Ok(item("B", byte_offset(rest)?, "byte")),
        "W" | "WORD" => Ok(item("W", byte_offset(rest)?, "word")),
        "INT" => Ok(item("W", byte_offset(rest)?, "int")),
        "D" | "DWORD" => Ok(item("D", byte_offset(rest)?, "dword")),
        "DINT" => Ok(item("D", byte_offset(rest)?, "dint")),
        "REAL" => Ok(item("D", byte_offset(rest)?, "real")),
        "S" | "STRING" | "C" | "CHAR" | "DT" | "DATE" | "TOD" | "TIME" | "S5TIME" => {
            Err(ItemError::Text)
        }
        _ => Err(ItemError::Unsupported),
    }
}

fn area_field(s: &str) -> Result<S7Item, ItemError> {
    let (area, rest) = match s.as_bytes().first() {
        Some(b'M') => ('M', &s[1..]),
        Some(b'I') | Some(b'E') => ('I', &s[1..]),
        Some(b'Q') | Some(b'A') => ('Q', &s[1..]),
        _ => return Err(ItemError::Unsupported),
    };
    let (kind, number) = split_type(rest);
    let item = |prefix: &str, data_type: &'static str| -> Result<S7Item, ItemError> {
        Ok(S7Item {
            address: format!("{area}{prefix}{}", byte_offset(number)?),
            data_type,
        })
    };
    match kind {
        "" | "X" => {
            let (byte, bit) = bit_offset(number)?;
            Ok(S7Item {
                address: format!("{area}{byte}.{bit}"),
                data_type: "bool",
            })
        }
        "B" | "BYTE" => item("B", "byte"),
        "W" | "WORD" => item("W", "word"),
        "INT" => item("W", "int"),
        "D" | "DWORD" => item("D", "dword"),
        "DINT" => item("D", "dint"),
        "REAL" => item("D", "real"),
        "S" | "STRING" => Err(ItemError::Text),
        _ => Err(ItemError::Unsupported),
    }
}

/// A Modbus item as a Voltrus register.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModbusItem {
    /// `holding`, `input`, `coil` or `discrete`.
    pub area: &'static str,
    /// 0-based protocol address.
    pub address: u16,
    /// A Voltrus register type (`int16`, `float32`, ...); `None` for a bit.
    pub register_type: Option<&'static str>,
}

/// Parse a Modbus TCP DAServer item: a 5- or 6-digit reference (`40001`,
/// `400001`, `30010`, `00001`, `10001`) with an optional type suffix after a
/// space: `F` float, `L` 32-bit signed, `U` 32-bit unsigned, `I`/`S` 16-bit
/// signed. Without a suffix a register is 16-bit signed for an integer or
/// real tag. A bit inside a register (`40001:3`) is not read.
pub fn parse_modbus(item: &str) -> Result<ModbusItem, ItemError> {
    let item = item.trim();
    let (number, suffix) = match item.split_once(char::is_whitespace) {
        Some((n, s)) => (n, s.trim().to_ascii_uppercase()),
        None => (item, String::new()),
    };
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ItemError::Unsupported);
    }
    let (digit, offset) = match number.len() {
        5 | 6 => (number.as_bytes()[0], &number[1..]),
        _ => return Err(ItemError::Unsupported),
    };
    let reference: u32 = offset.parse().map_err(|_| ItemError::Unsupported)?;
    if reference == 0 || reference > 65536 {
        return Err(ItemError::Unsupported);
    }
    let address = (reference - 1) as u16;
    let area = match digit {
        b'0' => "coil",
        b'1' => "discrete",
        b'3' => "input",
        b'4' => "holding",
        _ => return Err(ItemError::Unsupported),
    };
    let register_type = match (area, suffix.as_str()) {
        ("coil" | "discrete", "") => None,
        ("coil" | "discrete", _) => return Err(ItemError::Unsupported),
        (_, "") | (_, "I") | (_, "S") => Some("int16"),
        (_, "F") => Some("float32"),
        (_, "L") => Some("int32"),
        (_, "U") => Some("uint32"),
        _ => return Err(ItemError::Unsupported),
    };
    Ok(ModbusItem {
        area,
        address,
        register_type,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s7(item: &str) -> (String, &'static str) {
        let i = parse_s7(item).unwrap();
        (i.address, i.data_type)
    }

    #[test]
    fn s7_data_block_items() {
        assert_eq!(s7("DB10,REAL4"), ("DB10.DBD4".into(), "real"));
        assert_eq!(s7("db10,real4 "), ("DB10.DBD4".into(), "real"));
        assert_eq!(s7("DB1,X0.3"), ("DB1.DBX0.3".into(), "bool"));
        assert_eq!(s7("DB1,X 12.7"), ("DB1.DBX12.7".into(), "bool"));
        assert_eq!(s7("DB5,INT2"), ("DB5.DBW2".into(), "int"));
        assert_eq!(s7("DB5,INT 2"), ("DB5.DBW2".into(), "int"));
        assert_eq!(s7("DB5,W2"), ("DB5.DBW2".into(), "word"));
        assert_eq!(s7("DB5,WORD2"), ("DB5.DBW2".into(), "word"));
        assert_eq!(s7("DB5,DINT8"), ("DB5.DBD8".into(), "dint"));
        assert_eq!(s7("DB5,D8"), ("DB5.DBD8".into(), "dword"));
        assert_eq!(s7("DB5,DWORD8"), ("DB5.DBD8".into(), "dword"));
        assert_eq!(s7("DB5,B1"), ("DB5.DBB1".into(), "byte"));
    }

    #[test]
    fn s7_area_items() {
        assert_eq!(s7("M10.2"), ("M10.2".into(), "bool"));
        assert_eq!(s7("MX10.2"), ("M10.2".into(), "bool"));
        assert_eq!(s7("MW20"), ("MW20".into(), "word"));
        assert_eq!(s7("MINT20"), ("MW20".into(), "int"));
        assert_eq!(s7("MD4"), ("MD4".into(), "dword"));
        assert_eq!(s7("MREAL4"), ("MD4".into(), "real"));
        assert_eq!(s7("I0.1"), ("I0.1".into(), "bool"));
        assert_eq!(s7("E0.1"), ("I0.1".into(), "bool"));
        assert_eq!(s7("IW64"), ("IW64".into(), "word"));
        assert_eq!(s7("Q4.0"), ("Q4.0".into(), "bool"));
        assert_eq!(s7("A4.0"), ("Q4.0".into(), "bool"));
        assert_eq!(s7("QW80"), ("QW80".into(), "word"));
    }

    #[cfg(feature = "s7")]
    #[test]
    fn every_parsed_s7_item_is_a_valid_voltrus_address() {
        for item in [
            "DB10,REAL4",
            "DB1,X0.3",
            "DB5,INT2",
            "DB5,D8",
            "DB5,B1",
            "M10.2",
            "MW20",
            "MD4",
            "I0.1",
            "IW64",
            "Q4.0",
        ] {
            let i = parse_s7(item).unwrap();
            crate::s7::S7Tag::resolve(&i.address, i.data_type)
                .unwrap_or_else(|e| panic!("{item}: {e}"));
        }
    }

    #[test]
    fn s7_items_that_are_refused() {
        assert_eq!(parse_s7("DB5,STRING10.20"), Err(ItemError::Text));
        assert_eq!(parse_s7("DB5,S10.20"), Err(ItemError::Text));
        assert_eq!(parse_s7("DB1,X0.8"), Err(ItemError::Unsupported));
        assert_eq!(parse_s7("DB1,D"), Err(ItemError::Unsupported));
        assert_eq!(parse_s7("DB1,W2TR"), Err(ItemError::Unsupported));
        assert_eq!(parse_s7("DBX,REAL0"), Err(ItemError::Unsupported));
        assert_eq!(parse_s7("T5"), Err(ItemError::Unsupported));
        assert_eq!(parse_s7(""), Err(ItemError::Unsupported));
    }

    #[test]
    fn modbus_items() {
        let m = parse_modbus("40001").unwrap();
        assert_eq!(
            (m.area, m.address, m.register_type),
            ("holding", 0, Some("int16"))
        );
        let m = parse_modbus("400010 F").unwrap();
        assert_eq!(
            (m.area, m.address, m.register_type),
            ("holding", 9, Some("float32"))
        );
        let m = parse_modbus("30005 L").unwrap();
        assert_eq!(
            (m.area, m.address, m.register_type),
            ("input", 4, Some("int32"))
        );
        let m = parse_modbus("00017").unwrap();
        assert_eq!((m.area, m.address, m.register_type), ("coil", 16, None));
        let m = parse_modbus("10001").unwrap();
        assert_eq!((m.area, m.register_type), ("discrete", None));
        assert!(parse_modbus("40001:3").is_err());
        assert!(parse_modbus("40001 X").is_err());
        assert!(parse_modbus("50001").is_err());
        assert!(parse_modbus("4001").is_err());
        assert!(parse_modbus("40000").is_err());
    }
}
