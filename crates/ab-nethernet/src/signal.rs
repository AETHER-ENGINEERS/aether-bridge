//! NetherNet signalling text: `TYPE connectionId data` (df-mc/nethernet-spec).

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// The client's SDP offer.
    ConnectRequest,
    /// Our SDP answer.
    ConnectResponse,
    /// One ICE candidate.
    CandidateAdd,
    /// A numeric session error.
    ConnectError,
}

impl Kind {
    fn as_str(&self) -> &'static str {
        match self {
            Kind::ConnectRequest => "CONNECTREQUEST",
            Kind::ConnectResponse => "CONNECTRESPONSE",
            Kind::CandidateAdd => "CANDIDATEADD",
            Kind::ConnectError => "CONNECTERROR",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signal {
    pub kind: Kind,
    pub connection_id: u64,
    pub data: String,
}

impl Signal {
    pub fn parse(text: &str) -> Option<Signal> {
        let mut parts = text.splitn(3, ' ');
        let kind = match parts.next()? {
            "CONNECTREQUEST" => Kind::ConnectRequest,
            "CONNECTRESPONSE" => Kind::ConnectResponse,
            "CANDIDATEADD" => Kind::CandidateAdd,
            "CONNECTERROR" => Kind::ConnectError,
            _ => return None,
        };
        let connection_id = parts.next()?.parse().ok()?;
        Some(Signal { kind, connection_id, data: parts.next().unwrap_or("").to_string() })
    }
}

impl std::fmt::Display for Signal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {} {}", self.kind.as_str(), self.connection_id, self.data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_prints() {
        let s = Signal::parse("CONNECTREQUEST 1234 v=0\r\no=- 1 2 IN IP4 127.0.0.1").unwrap();
        assert_eq!(s.kind, Kind::ConnectRequest);
        assert_eq!(s.connection_id, 1234);
        assert!(s.data.starts_with("v=0"));
        assert_eq!(Signal::parse(&s.to_string()), Some(s));
        assert_eq!(Signal::parse("HELLO 1 x"), None);
    }
}
