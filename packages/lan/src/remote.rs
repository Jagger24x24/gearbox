//! The remote control of the game's dedicated server: XML-RPC with a length and a number in front.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};

const GREETING: &[u8] = b"GBXRemote 2";
/// Calls have this bit in their number, what the server tells by itself hasn't.
const CALL: u32 = 1 << 31;
const PATIENCE: Duration = Duration::from_secs(5);
const LONGEST: usize = 1 << 20;

pub struct Remote {
    stream: TcpStream,
    number: u32,
}

impl Remote {
    pub fn connect(port: u16, password: &str) -> Result<Self> {
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .context("Trackmania's server doesn't take orders yet")?;
        stream.set_read_timeout(Some(PATIENCE))?;
        let mut remote = Self { stream, number: CALL };
        ensure!(remote.read_part()? == GREETING, "Trackmania's server greets in another way");
        remote.call("Authenticate", &["SuperAdmin", password])?;
        Ok(remote)
    }

    fn read_part(&mut self) -> Result<Vec<u8>> {
        let length = self.read_number()? as usize;
        self.read_bytes(length)
    }

    fn read_number(&mut self) -> Result<u32> {
        let mut number = [0; 4];
        self.stream.read_exact(&mut number)?;
        Ok(u32::from_le_bytes(number))
    }

    fn read_bytes(&mut self, length: usize) -> Result<Vec<u8>> {
        ensure!(length <= LONGEST, "an answer of {length} bytes");
        let mut bytes = vec![0; length];
        self.stream.read_exact(&mut bytes)?;
        Ok(bytes)
    }

    /// Give an order, and fail if the server refuses it.
    pub fn call(&mut self, method: &str, texts: &[&str]) -> Result<()> {
        self.number += 1;
        let call = request(method, texts);
        let head = [(call.len() as u32).to_le_bytes(), self.number.to_le_bytes()].concat();
        self.stream.write_all(&[&head, call.as_bytes()].concat())?;
        loop {
            let length = self.read_number()? as usize;
            let number = self.read_number()?;
            let answer = self.read_bytes(length)?;
            if number == self.number {
                return check(&String::from_utf8_lossy(&answer)).with_context(|| method.to_string());
            }
        }
    }
}

fn request(method: &str, texts: &[&str]) -> String {
    let value = |text: &&str| format!("<param><value><string>{}</string></value></param>", escaped(text));
    let values: String = texts.iter().map(value).collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><methodCall><methodName>{method}</methodName>\
         <params>{values}</params></methodCall>"
    )
}

fn check(answer: &str) -> Result<()> {
    if !answer.contains("<fault>") {
        return Ok(());
    }
    let reason = answer.split_once("<string>").and_then(|(_, rest)| rest.split_once("</string>"));
    bail!("Trackmania's server says: {}", reason.map_or("no", |(reason, _)| reason))
}

/// Text as it is written in XML.
pub fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_tells_why() {
        let fault = "<fault><value><struct><member><name>faultString</name><value>\
                     <string>Map already added.</string></value></member></struct></value></fault>";
        let error = check(fault).unwrap_err().to_string();
        assert_eq!(error, "Trackmania's server says: Map already added.");
        assert!(check("<params><param><value><boolean>1</boolean></value></param></params>").is_ok());
        assert!(request("InsertMap", &["a&b"]).contains("<string>a&amp;b</string>"));
    }
}
