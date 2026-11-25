//! The Einnahmenüberschussrechnung of a year as a Meldung over the payments of the Journal.

use decuma_commands::{Code, Ctx, Error};

use crate::jahr_meldung::Berechnung;

pub async fn als_meldung(_ctx: &mut Ctx, _jahr: i32) -> Result<Berechnung, Error> {
    Err(Error::new(Code::Conflict, "not built"))
}
