//! ZIP 321 payment requests, as the `zip321` crate reads them.
use serde_json::{json, Value};
use zip321::TransactionRequest;

/// The payments of [uri] in the order of their indices, or `None` for a URI
/// that is not a payment request or pays nobody.
pub(crate) fn read(uri: &str) -> Option<Value> {
    // A URI scheme is case-insensitive. The crate reads the lowercase one.
    let (scheme, rest) = uri.split_once(':')?;
    if !scheme.eq_ignore_ascii_case("zcash") {
        return None;
    }
    let request = TransactionRequest::from_uri(&format!("zcash:{rest}")).ok()?;
    let payments = request.payments().values().map(|payment| {
        json!({
            "address": payment.recipient_address().encode(),
            "amount": payment.amount().map(u64::from),
            "memo": payment.memo().map(|memo| zip321::memo_to_base64(memo)),
            "label": payment.label(),
            "message": payment.message(),
        })
    });
    let payments: Vec<Value> = payments.collect();
    (!payments.is_empty()).then(|| json!(payments))
}

#[cfg(test)]
mod tests {
    use super::read;
    use serde_json::json;

    const TRANSPARENT: &str = "t1PKtYdJJHhc3Pxowmznkg7vdTwnhEsCvR4";
    const UNIFIED: &str = "u1qpatys4zruk99pg59gcscrt7y6akvl9vrhcfyhm9yxvxz7h87q6n8cgrzzpe9zru68uq39uhmlpp5uefxu0su5uqyqfe5zp3tycn0ecl";

    #[test]
    fn the_payments_keep_the_order_of_their_indices() {
        let uri = format!(
            "ZCash:?address.12={TRANSPARENT}&amount.12=0.00000001&address={UNIFIED}\
             &memo=SGk&label=a%20b&message=%C3%BC"
        );
        let unified =
            json!({"address":UNIFIED,"amount":null,"memo":"SGk","label":"a b","message":"\u{fc}"});
        let transparent =
            json!({"address":TRANSPARENT,"amount":1,"memo":null,"label":null,"message":null});
        assert_eq!(read(&uri), Some(json!([unified, transparent])));
    }

    #[test]
    fn what_is_not_a_request_or_pays_nobody_is_not_read() {
        let memo = |bytes: usize| "QUFB".repeat(bytes / 3);
        assert!(read(&format!("zcash:{UNIFIED}?memo={}", memo(510))).is_some());
        for uri in [
            "".into(),
            "zcash".into(),
            "zcash:".into(),
            "zcash:?".into(),
            format!("bitcoin:{TRANSPARENT}"),
            format!(" zcash:{TRANSPARENT}"),
            format!("zcash:{TRANSPARENT}#a"),
            format!("zcash:{}", TRANSPARENT.replace("CvR4", "CvR5")),
            "zcash:?amount.2=1".into(),
            format!("zcash:?address.0={TRANSPARENT}"),
            format!("zcash:{TRANSPARENT}?address={UNIFIED}"),
            format!("zcash:{TRANSPARENT}?amount=1&amount=2"),
            format!("zcash:{TRANSPARENT}?amount=0"),
            format!("zcash:{TRANSPARENT}?amount=21000001"),
            format!("zcash:{TRANSPARENT}?amount=0.000000001"),
            format!("zcash:{TRANSPARENT}?amount=-1"),
            format!("zcash:{TRANSPARENT}?memo=SGk"),
            format!("zcash:{TRANSPARENT}?req-new=1"),
            format!("zcash:{UNIFIED}?memo=SGk="),
            format!("zcash:{UNIFIED}?memo={}", memo(513)),
        ] {
            assert_eq!(read(&uri), None, "{uri}");
        }
    }
}
