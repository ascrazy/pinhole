//! Pure rules: from what a sign says to what should change in OpenStreetMap, and what the mapper's
//! decisions do to that. The server has the final say. The phone uses the same rules to show a result
//! before the server has answered.

pub mod edit;
pub mod hours;
pub mod review;
pub mod text;
