//! AST emitter.

use crate::ast::{NativeDoc, NativeItem, NativeNode, NativeProp, NativeValue};
use crate::events::Event;
use crate::writer::Writer;
use std::borrow::Cow;

/// Build native format text from a [`NativeDoc`].
pub fn build(doc: &NativeDoc) -> String {
    // The writer only ever passes on whole `str`s.
    String::from_utf8(build_bytes(doc)).expect("native output is UTF-8")
}

pub(crate) fn build_bytes(doc: &NativeDoc) -> Vec<u8> {
    let mut writer = Writer::new(Vec::new());
    writer.write_event(Event::StartDocument { bom: doc.bom });
    for item in &doc.items {
        match item {
            NativeItem::Content(node) => write(&mut writer, Task::Node(node)),
            NativeItem::Metadata { props, .. } => {
                writer.write_event(Event::StartMetadata);
                write(&mut writer, Task::Props(props));
                writer.write_event(Event::EndMetadata);
            }
            NativeItem::Resources { resources, .. } => {
                writer.write_event(Event::StartResources);
                for resource in resources {
                    writer.write_event(Event::StartResource);
                    write(&mut writer, Task::Props(&resource.props));
                    writer.write_event(Event::EndResource);
                }
                writer.write_event(Event::EndResources);
            }
        }
    }
    writer.write_event(Event::EndDocument);
    writer.finish()
}

enum Task<'a> {
    Node(&'a NativeNode),
    Nodes(&'a [NativeNode]),
    Props(&'a [NativeProp]),
    Value(&'a NativeValue),
    Values(&'a [NativeValue]),
    End(Event<'static>),
}

/// Nesting is tracked on the heap; recursion would overflow on deep trees.
fn write(writer: &mut Writer<Vec<u8>>, task: Task<'_>) {
    let mut stack = vec![task];
    while let Some(task) = stack.pop() {
        match task {
            Task::Node(node) => {
                writer.write_event(Event::StartNode {
                    kind: Cow::Borrowed(&node.kind),
                });
                stack.push(Task::End(Event::EndNode));
                stack.push(Task::Nodes(&node.children));
                stack.push(Task::Props(&node.props));
            }
            Task::Nodes(nodes) => {
                if let Some((first, rest)) = nodes.split_first() {
                    stack.push(Task::Nodes(rest));
                    stack.push(Task::Node(first));
                }
            }
            Task::Props(props) => {
                if let Some((first, rest)) = props.split_first() {
                    writer.write_event(Event::Key(Cow::Borrowed(&first.key)));
                    stack.push(Task::Props(rest));
                    stack.push(Task::Value(&first.value));
                }
            }
            Task::Values(values) => {
                if let Some((first, rest)) = values.split_first() {
                    stack.push(Task::Values(rest));
                    stack.push(Task::Value(first));
                }
            }
            Task::Value(value) => match value {
                NativeValue::String(value) => {
                    writer.write_event(Event::String(Cow::Borrowed(value)));
                }
                NativeValue::Int(value) => writer.write_event(Event::Int(*value)),
                NativeValue::Float(value) => writer.write_event(Event::Float(*value)),
                NativeValue::Bool(value) => writer.write_event(Event::Bool(*value)),
                NativeValue::List(values) => {
                    writer.write_event(Event::StartList);
                    stack.push(Task::End(Event::EndList));
                    stack.push(Task::Values(values));
                }
                NativeValue::Map(props) => {
                    writer.write_event(Event::StartMap);
                    stack.push(Task::End(Event::EndMap));
                    stack.push(Task::Props(props));
                }
            },
            Task::End(event) => writer.write_event(event),
        }
    }
}
