//! The only requests a paired phone can make. One externally tagged JSON
//! object, e.g. {"fetch":{"since":null}}. The link owns framing and TLS.

use super::{Answer, Client, Device, Fault, Hub, Listing, Push, Result, Tag, fetch};
use crate::link::Workspace;
use crate::sync::record::policy::Category;
use local_charts_market_core::lock::lock;
use serde::{Deserialize, Serialize};
use std::io::{self, Write};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Fetch {
        #[serde(deserialize_with = "Option::deserialize")]
        since: Option<Tag>,
        /// Echo the scope saved alongside the cursor. It never grants access.
        sharing: Option<Vec<String>>,
        format: Option<super::PhoneFormat>,
        /// Last contiguous write already installed in the phone's local cache.
        installed: Option<super::fetch::Installed>,
        /// Opt in to a streaming DVZ1 listing. Earlier readers require JSON.
        #[serde(default)]
        pack: bool,
    },
    Ack {
        cursor: Tag,
    },
    Push(Push),
    Edit(Push),
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Response {
    Listing(Listing),
    Acknowledged { cursor: Tag },
    Answer(Answer),
    Error(Fault),
}

impl Client {
    fn respond(mut self, request: Request) -> Result<Response> {
        match request {
            Request::Fetch {
                since,
                sharing,
                format,
                installed,
                pack: _,
            } => {
                self.format = format;
                // Turning a category on makes unchanged records visible too.
                // Only accept a delta against a listing with the same scope.
                let same = self.sharing.as_ref().is_none_or(|current| {
                    sharing.as_ref().is_some_and(|saved| {
                        current
                            .iter()
                            .map(|c| c.key())
                            .eq(saved.iter().map(String::as_str))
                    })
                });
                if installed.is_some() && self.format.is_none() {
                    return Err(Fault::Invalid);
                }
                self.fetch_delta(if same { since } else { None }, installed)
                    .map(Response::Listing)
            }
            Request::Ack { cursor } => {
                self.acknowledge(cursor)?;
                Ok(Response::Acknowledged { cursor })
            }
            Request::Push(batch) => self.push(&batch).map(Response::Answer),
            Request::Edit(batch) => {
                self.format = Some(super::PhoneFormat::Workspace);
                self.push(&batch).map(Response::Answer)
            }
        }
    }
}

impl Hub {
    pub(crate) fn exchange_selected(
        &self,
        phone: &str,
        request: &[u8],
        reply: &mut dyn Write,
        sharing: Option<Vec<Category>>,
        committed: impl FnOnce(),
    ) -> io::Result<()> {
        // Merely being allowed to see charts does not grant workspace access.
        // The host must have separately paired this id as a phone here.
        let client = self.client_at(&lock(&self.db).main, phone, Device::Phone);
        let mut packed = false;
        let response = client
            .and_then(|mut client| {
                client.sharing = sharing;
                let request: Request =
                    serde_json::from_slice(request).map_err(|_| Fault::Invalid)?;
                packed = matches!(
                    &request,
                    Request::Fetch {
                        pack: true,
                        format: Some(_),
                        ..
                    }
                );
                client.respond(request)
            })
            .unwrap_or_else(Response::Error);
        if let Response::Answer(Answer {
            outcome: super::Outcome::Committed(_),
            ..
        }) = &response
        {
            // The commit is durable even if the connection drops while sending its reply.
            committed();
        }
        if packed && matches!(&response, Response::Listing(page) if !page.rows.is_empty()) {
            // Share one compression window across repeated drawing styles and
            // record headers. Do this outside the database transaction, writing
            // into the bounded socket queue without a second full listing.
            use flate2::{Compression, write::ZlibEncoder};
            reply.write_all(b"DVZ1")?;
            let mut stream = ZlibEncoder::new(reply, Compression::fast());
            {
                let mut buffer = io::BufWriter::new(&mut stream);
                serde_json::to_writer(&mut buffer, &response).map_err(io::Error::other)?;
                buffer.flush()?;
            }
            stream.finish()?;
            return Ok(());
        }
        serde_json::to_writer(reply, &response).map_err(io::Error::other)
    }
}

impl Workspace for Hub {
    fn exchange(&self, phone: &str, request: &[u8], reply: &mut dyn Write) -> io::Result<()> {
        self.exchange_selected(phone, request, reply, None, || {})
    }

    fn retain_phones(&self, paired: &[String]) -> io::Result<()> {
        lock(&self.db)
            .write(|db| {
                let mut query = db.prepare("SELECT device FROM hub_peer WHERE phone=1")?;
                let phones = query
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                for phone in phones {
                    if !paired.contains(&phone) {
                        db.execute("DELETE FROM hub_peer WHERE device=?1 AND phone=1", [phone])?;
                    }
                }
                fetch::compact(db, (self.clock)())
            })
            .map_err(|fault| io::Error::other(format!("direct-sync/{fault:?}")))
    }
}
