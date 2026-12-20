//! Shared validation for downloads of executable packages. Never append a
//! response unless the server has returned the exact requested byte interval.
use reqwest::{header, StatusCode};
use std::time::Duration;

pub(crate) const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const SLOW_FOR: Duration = Duration::from_secs(12);
pub(crate) const SLOW_BPS: u64 = 1 << 20;
pub(crate) const SWITCH_REMAINING: u64 = 8 << 20;

pub(crate) fn strong_etag(headers: &header::HeaderMap) -> Option<&str> {
    headers.get(header::ETAG)?.to_str().ok().filter(|tag| {
        tag.len() >= 2 && tag.len() <= 512 && tag.starts_with('"') && tag.ends_with('"')
            && tag[1..tag.len() - 1].bytes().all(|c| c == 0x21 || (0x23..=0x7e).contains(&c))
    })
}

pub(crate) fn response_total(
    status: StatusCode, headers: &header::HeaderMap, length: Option<u64>,
    offset: u64, known: Option<u64>, limit: u64, validator: Option<&str>,
) -> Result<Option<u64>, String> {
    if headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().starts_with("text/html"))
        || headers.get(header::CONTENT_ENCODING).and_then(|v| v.to_str().ok())
            .is_some_and(|v| !v.eq_ignore_ascii_case("identity"))
    {
        return Err("下载源未返回原始文件".into());
    }
    if offset == 0 {
        if status != StatusCode::OK {
            return Err(format!("下载返回 HTTP {}", status.as_u16()));
        }
        let total = known.or(length);
        if total.is_some_and(|n| n == 0 || n > limit)
            || known.zip(length).is_some_and(|(a, b)| a != b)
        {
            return Err("下载大小与发布记录不一致".into());
        }
        return Ok(total);
    }
    let total = known.filter(|&total| offset < total && total <= limit)
        .ok_or("续传范围无效")?;
    if status != StatusCode::PARTIAL_CONTENT
        || headers.get(header::CONTENT_RANGE).and_then(|v| v.to_str().ok())
            != Some(format!("bytes {offset}-{}/{total}", total - 1).as_str())
        || length.is_some_and(|n| n != total - offset)
        || validator.is_some_and(|tag| strong_etag(headers) != Some(tag))
    {
        return Err("下载源不支持正确的续传范围或文件已变更".into());
    }
    Ok(Some(total))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinguishes_full_unknown_length_mismatches_and_exact_partial() {
        let mut h = header::HeaderMap::new();
        assert_eq!(response_total(StatusCode::OK,&h,None,0,None,100,None).unwrap(),None);
        assert!(response_total(StatusCode::OK,&h,Some(101),0,None,100,None).is_err());
        assert!(response_total(StatusCode::OK,&h,Some(9),0,Some(8),100,None).is_err());
        h.insert(header::CONTENT_RANGE,"bytes 4-7/8".parse().unwrap());
        h.insert(header::ETAG,"\"first\"".parse().unwrap());
        assert_eq!(response_total(StatusCode::PARTIAL_CONTENT,&h,Some(4),4,Some(8),100,Some("\"first\"")).unwrap(),Some(8));
        assert!(response_total(StatusCode::OK,&h,Some(8),4,Some(8),100,Some("\"first\"")).is_err());
        assert!(response_total(StatusCode::PARTIAL_CONTENT,&h,Some(4),4,Some(8),100,Some("\"changed\"")).is_err());
        h.insert(header::CONTENT_RANGE,"bytes 3-7/8".parse().unwrap());
        assert!(response_total(StatusCode::PARTIAL_CONTENT,&h,Some(5),4,Some(8),100,None).is_err());
        h.insert(header::ETAG,"W/\"first\"".parse().unwrap());
        assert_eq!(strong_etag(&h),None);
        h.insert(header::CONTENT_ENCODING,"gzip".parse().unwrap());
        assert!(response_total(StatusCode::OK,&h,None,0,None,100,None).is_err());
    }
}
