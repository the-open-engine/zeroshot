//! Snapshot wire records. Rust is the source of the generated schema and TypeScript.
use super::*;

record! { HarnessStyle {
   required {
       name: String,
       color: String,
       cloak: String,
       glow: String,
   }
   optional {

   }
   nullable {

   }
}}

record! { HarnessIdentity {
   required {

   }
   optional {
       harness: String,
       label: String,
       harness_style: HarnessStyle,
       harness_style_trail: Vec<(i64, HarnessStyle)>,
   }
   nullable {

   }
}}

record! { HarnessDescriptor {
   required {
       id: String,
       name: String,
       label: String,
       style: HarnessDescriptorStyle,
   }
   optional {
       models: Vec<String>,
   }
   nullable {

   }
}}

record! { HarnessDescriptorStyle {
   required {
       color: String,
       cloak: String,
       glow: String,
   }
   optional {

   }
   nullable {

   }
}}

record! { Connections {
   required {
       at: i64,
       edges: Vec<ConnectionEdge>,
   }
   optional {

   }
   nullable {

   }
}}

record! { ConnectionEdge {
   required {
       source: String,
       target: String,
       channel: ConnectionEdgeChannel,
       score: f64,
       support: i64,
   }
   optional {

   }
   nullable {

   }
}}

string_enum! { ConnectionEdgeChannel {
    Reference => "reference",
    CoChange => "co_change",
}}
