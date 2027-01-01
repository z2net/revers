use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use pdb::{FallibleIterator, TypeData, TypeIndex, TypeInformation};

use crate::{TypeFact, TypeReference};

pub(super) fn id(index: TypeIndex) -> String {
    format!("pdb:{:#x}", index.0)
}

pub(super) fn types(table: &TypeInformation<'_>) -> Result<Vec<TypeFact>> {
    let mut found = Vec::new();
    let mut complete = BTreeMap::new();
    let mut required = BTreeSet::new();
    let mut cursor = table.iter();
    let mut finder = table.finder();
    while let Some(entry) = cursor.next()? {
        finder.update(&cursor);
        let data = match entry.parse() {
            Ok(data) => data,
            Err(pdb::Error::UnimplementedTypeKind(_)) => continue,
            Err(error) => return Err(error.into()),
        };
        let item = entry.index();
        let mut fact = TypeFact {
            id: id(item), name: data.name().map_or_else(String::new, |name| name.to_string().into_owned()),
            original: None, kind: String::new(), scope: "PDB".into(), size: None, references: Vec::new(),
        };
        let mut refer = |name: &str, index: TypeIndex| {
            required.insert(index);
            fact.references.push(TypeReference { name: name.into(), target: id(index) });
        };
        let (kind, unique, forward) = match data {
            TypeData::Class(t) => {
                if let Some(fields) = t.fields { refer("fields", fields); }
                if let Some(base) = t.derived_from { refer("base", base); }
                fact.size = (!t.properties.forward_reference()).then_some(t.size);
                (format!("{:?}", t.kind), t.unique_name, t.properties.forward_reference())
            }
            TypeData::Union(t) => {
                refer("fields", t.fields);
                fact.size = (!t.properties.forward_reference()).then_some(t.size);
                ("Union".into(), t.unique_name, t.properties.forward_reference())
            }
            TypeData::Enumeration(t) => {
                refer("underlying", t.underlying_type);
                refer("values", t.fields);
                ("Enum".into(), t.unique_name, t.properties.forward_reference())
            }
            TypeData::FieldList(t) => {
                for field in t.fields {
                    match field {
                        TypeData::Member(f) => refer(&f.name.to_string(), f.field_type),
                        TypeData::StaticMember(f) => refer(&f.name.to_string(), f.field_type),
                        TypeData::Nested(f) => refer(&f.name.to_string(), f.nested_type),
                        TypeData::BaseClass(f) => refer("base", f.base_class),
                        TypeData::VirtualBaseClass(f) => refer("virtual base", f.base_class),
                        TypeData::OverloadedMethod(f) => refer(&f.name.to_string(), f.method_list),
                        TypeData::Method(f) => refer(&f.name.to_string(), f.method_type),
                        _ => {}
                    }
                }
                if let Some(next) = t.continuation { refer("continued", next); }
                ("Fields".into(), None, false)
            }
            TypeData::Pointer(t) => {
                refer("pointee", t.underlying_type);
                if let Some(class) = t.containing_class { refer("class", class); }
                fact.size = Some(u64::from(t.attributes.size())).filter(|&size| size > 0);
                ("Pointer".into(), None, false)
            }
            TypeData::Modifier(t) => {
                refer("underlying", t.underlying_type);
                ("Modifier".into(), None, false)
            }
            TypeData::Array(t) => {
                refer("element", t.element_type);
                fact.size = t.dimensions.last().copied().map(u64::from);
                ("Array".into(), None, false)
            }
            TypeData::Procedure(t) => {
                if let Some(ret) = t.return_type { refer("returns", ret); }
                refer("parameters", t.argument_list);
                ("Procedure".into(), None, false)
            }
            TypeData::ArgumentList(t) => {
                for parameter in t.arguments { refer("parameter", parameter); }
                ("Parameters".into(), None, false)
            }
            TypeData::Bitfield(t) => {
                refer("underlying", t.underlying_type);
                ("Bitfield".into(), None, false)
            }
            _ => continue,
        };
        fact.kind = kind;
        let unique = unique.map(|name| name.to_string().into_owned());
        fact.original = unique.clone().or_else(|| (!fact.name.is_empty()).then(|| fact.name.clone()));
        if let Some(name) = &unique && !forward {
            complete.entry(name.clone()).and_modify(|entry| *entry = None).or_insert(Some(fact.id.clone()));
        }
        found.push((fact, unique.filter(|_| forward)));
    }
    for index in required.into_iter().filter(|index| index.0 < 0x1000) {
        let Ok(item) = finder.find(index) else { continue };
        if let Ok(TypeData::Primitive(primitive)) = item.parse() {
            let fact = TypeFact { id: id(index), name: format!("{:?}", primitive.kind), kind: "Primitive".into(),
                original: None, scope: "PDB".into(), size: None, references: Vec::new() };
            found.push((fact, None));
        }
    }
    Ok(found.into_iter().map(|(mut fact, forward)| {
        if let Some(name) = forward && let Some(Some(target)) = complete.get(&name) {
            fact.references.push(TypeReference { name: "definition".into(), target: target.clone() });
        }
        fact
    }).collect())
}
