//! Private per-download metadata for generated subtitle proofreading. The task
//! list exports only counts/ranges, never a subtitle path, text or review key.
use crate::polish::ProofreadSkipRange;
use crate::{review_details, videos::SubtitleAction};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Summary {
    skipped: usize,
    details: Vec<ProofreadSkipRange>,
    can_retry: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReviewSummary {
    skipped: usize,
    can_read: bool,
}

#[derive(Serialize)]
pub(crate) struct ReviewChange {
    pub(crate) passed: usize,
    pub(crate) rows: Vec<review_details::ReviewRow>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Record {
    video: PathBuf,
    output: PathBuf,
    action: SubtitleAction,
    proofread_key: Option<String>,
    review_key: Option<String>,
    review_skipped: usize,
    proofread_skipped: usize,
    details: Vec<ProofreadSkipRange>,
}

const LIMIT: u64 = 2 * 1024 * 1024;

fn file(local: &Path, id: &str) -> Option<PathBuf> {
    let (group, raw) = id.strip_prefix("v:").map_or(("kernel", id), |id| ("site", id));
    if raw.is_empty() || raw.len() > 120 || !raw.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) {
        return None;
    }
    Some(local.join("subtitle-review").join("downloads").join(format!("{group}-{raw}.json")))
}

fn write(local: &Path, id: &str, record: &Record) -> Result<(), String> {
    let target = file(local, id).ok_or("视频任务编号无效")?;
    let bytes = serde_json::to_vec(record).map_err(|_| "未能编码校对记录")?;
    if bytes.len() as u64 > LIMIT { return Err("校对记录过大".into()); }
    let parent = target.parent().ok_or("校对记录目录不可用")?;
    std::fs::create_dir_all(parent).map_err(|_| "无法创建校对记录目录")?;
    let tmp = parent.join(format!("pending-{:032x}.tmp", rand::random::<u128>()));
    let result = (|| {
        let mut output = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)
            .map_err(|_| "无法保存校对记录".to_owned())?;
        output.write_all(&bytes).and_then(|_| output.sync_all())
            .map_err(|_| "无法保存校对记录".to_owned())?;
        drop(output);
        crate::baidu::move_file(&tmp, &target, 1).map_err(|_| "无法更新校对记录".to_owned())
    })();
    if result.is_err() { let _ = std::fs::remove_file(tmp); }
    result
}

pub(crate) fn save(local: &Path, id: &str, video: &Path, action: SubtitleAction, result: &crate::engine::LocalSubtitleGeneration) {
    let record = Record {
        video: video.to_owned(), output: result.path.clone(), action,
        proofread_key: result.proofread_key.clone(), review_key: result.review_key.clone(),
        review_skipped: result.review_skipped, proofread_skipped: result.proofread_skipped,
        details: result.proofread_details.clone(),
    };
    // If the new result cannot be stored, never leave a stale retry target.
    if write(local,id,&record).is_err() { forget(local,id); }
}

pub(crate) fn forget(local: &Path, id: &str) {
    if let Some(path) = file(local, id) { let _ = std::fs::remove_file(path); }
}

fn load(local: &Path, id: &str, video: &Path) -> Option<Record> {
    let path = file(local, id)?;
    let info = crate::video_files::regular(&path).ok()?;
    if info.len() > LIMIT { return None; }
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() as u64 > LIMIT { return None; }
    let record: Record = serde_json::from_slice(&bytes).ok()?;
    if record.video != video || !record.action.generation() || record.output.parent() != video.parent()
        || !record.output.is_absolute() || !record.output.extension().is_some_and(|e| e.eq_ignore_ascii_case("ass"))
        || crate::video_files::regular(&record.output).is_err()
    { return None; }
    Some(record)
}

impl Record {
    fn can_retry(&self) -> bool {
        (self.proofread_key.is_some() || self.action.needs_original()) && self.proofread_skipped > 0 && !self.details.is_empty()
    }
    fn accept(&mut self, span: &ProofreadSkipRange, remaining: &[ProofreadSkipRange]) -> Result<(), String> {
        let position = self.details.iter().position(|x| x == span).ok_or("校对条目已经变化，请刷新后重试")?;
        self.details.splice(position..=position, remaining.iter().cloned());
        self.proofread_skipped = self.details.iter().map(|r| r.last.saturating_sub(r.first).saturating_add(1)).sum();
        Ok(())
    }
    fn label(&self) -> String {
        let mut text = self.action.generated_label().to_owned();
        if self.proofread_skipped > 0 { text.push_str(&format!("，{} 条未完成校对，已保留原文", self.proofread_skipped)); }
        if self.review_skipped > 0 { text.push_str(&format!("，{} 条未完成复审，已保留初译", self.review_skipped)); }
        text
    }
}

pub(crate) fn hydrate(local: &Path, task: &mut crate::api::Task, video: &Path) {
    if task.status != "done" || task.missing
        || task.id.starts_with("v:") && !task.polish.as_deref().is_some_and(|l| l.starts_with("已生成")) { return; }
    let Some(record) = load(local, &task.id, video) else { return };
    task.polish = Some(record.label());
    if record.review_skipped > 0 {
        task.subtitle_review = Some(ReviewSummary { skipped: record.review_skipped, can_read: record.review_key.is_some() });
    }
    if record.proofread_skipped > 0 {
        let can_retry = record.can_retry();
        task.subtitle_proofread = Some(Summary { skipped: record.proofread_skipped, details: record.details, can_retry });
    }
}

pub(crate) fn retry(local: &Path, id: &str, video: &Path, preferred: &str, span: ProofreadSkipRange,
    active: &dyn Fn() -> bool,
) -> Result<review_details::SourceRetryResult, String> {
    let mut record = load(local, id, video).ok_or("没有保留这条任务的原文校对详情")?;
    if !record.can_retry() || !record.details.contains(&span) { return Err("校对条目已经变化，请刷新后重试".into()); }
    let result = review_details::retry_source_guarded(local, &record.output, video,
        record.action.language().unwrap_or("original"), record.proofread_key.as_deref(),
        record.review_key.as_deref(), preferred, span.clone(), active)?;
    record.accept(&span, &result.details)?;
    if !active() { return Err("任务已改变，校对已取消".into()); }
    write(local,id,&record)?;
    if record.details.is_empty() {
        if let Some(key) = &record.proofread_key { let _ = review_details::discard_source(local,key,&record.output); }
    }
    Ok(result)
}

pub(crate) fn review_rows(local:&Path,id:&str,video:&Path, active:&dyn Fn()->bool) -> Result<Vec<review_details::ReviewRow>,String> {
    if !active() { return Err("任务已改变，未读取复审详情".into()); }
    let record=load(local,id,video).ok_or("没有保留这条任务的译文复审详情")?;
    let key=record.review_key.as_deref().ok_or("没有保留这条任务的译文复审详情")?;
    review_details::details(local,key,&record.output)
}

pub(crate) enum ReviewAction {
    Retry(Option<usize>),
    Edit { number:usize, zh:Option<String>, en:Option<String> },
}

pub(crate) fn change_review(local:&Path,id:&str,video:&Path,preferred:&str, action:ReviewAction,
    active:&dyn Fn()->bool) -> Result<ReviewChange,String> {
    let mut record=load(local,id,video).ok_or("没有保留这条任务的译文复审详情")?;
    let old=record.review_key.clone().ok_or("没有保留这条任务的译文复审详情")?;
    let result=match action {
        ReviewAction::Retry(number)=>review_details::retry_guarded(local,&old,&record.output,preferred,number,active,true)?,
        ReviewAction::Edit{number,zh,en}=>review_details::edit_guarded(local,&old,&record.output,number,zh.as_deref(),en.as_deref(),active,true)?,
    };
    record.review_skipped=result.rows.len();
    record.review_key=result.key;
    if !active() { return Err("任务已改变，复审记录未更新".into()); }
    write(local,id,&record)?;
    let _=review_details::discard(local,&old,&record.output);
    Ok(ReviewChange {passed:result.passed,rows:result.rows})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn download_metadata_legacy_is_empty_and_private_data_never_enters_task_json() {
        let local=std::env::temp_dir().join(format!("sd-download-proof-{:032x}",rand::random::<u128>()));
        std::fs::create_dir(&local).unwrap();
        let video=local.join("fictional.mp4");
        let output=local.join("fictional.ass");
        std::fs::write(&output,b"fixture").unwrap();
        let detail=ProofreadSkipRange{first:4,last:5,start_ms:100,end_ms:400,reason:crate::polish::ProofreadSkipReason::InvalidReply};
        let mut record=Record {video:video.clone(),output,action:SubtitleAction::Original,proofread_key:Some("private-test-receipt".into()),
            review_key:None,review_skipped:3,proofread_skipped:2,details:vec![detail.clone()]};
        let mut row:crate::api::Task=serde_json::from_str(r#"{"id":"v:member-1","status":"done"}"#).unwrap();
        row.polish=Some("已生成原文字幕，2 条未完成校对，已保留原文".into());
        hydrate(&local,&mut row,&video);
        assert!(row.subtitle_proofread.is_none());
        assert!(file(&local,"v:../member").is_none());
        write(&local,&row.id,&record).unwrap();
        hydrate(&local,&mut row,&video);
        let view=serde_json::to_value(&row).unwrap();
        assert_eq!(view["subtitleProofread"]["skipped"],2);
        assert_eq!(view["subtitleProofread"]["details"][0]["startMs"],100);
        assert_eq!(view["subtitleProofread"]["canRetry"],true);
        assert_eq!(view["subtitleReview"]["skipped"],3);
        assert_eq!(view["subtitleReview"]["canRead"],false);
        assert!(!view.to_string().contains("private-test-receipt"));
        assert!(!view.to_string().contains("fictional"));
        assert!(load(&local,&row.id,&local.join("another.mp4")).is_none());
        assert!(load(&local,"member-1",&video).is_none());
        let mut fake=detail.clone(); fake.first=5;
        assert!(record.accept(&fake,&[]).is_err());
        assert!(retry(&local,&row.id,&video,"",fake,&||true).unwrap_err().contains("条目已经变化"));
        record.accept(&detail,&[]).unwrap();
        write(&local,&row.id,&record).unwrap();
        let mut fresh:crate::api::Task=serde_json::from_str(r#"{"id":"v:member-1","status":"done"}"#).unwrap();
        fresh.polish=row.polish.clone();
        hydrate(&local,&mut fresh,&video);
        assert!(fresh.subtitle_proofread.is_none());
        assert!(fresh.polish.unwrap().contains("3 条未完成复审"));
        let receipt=file(&local,&row.id).unwrap();
        forget(&local,&row.id);
        assert!(!receipt.exists());
        std::fs::remove_file(record.output).unwrap();
        std::fs::remove_dir(receipt.parent().unwrap()).unwrap();
        std::fs::remove_dir(local.join("subtitle-review")).unwrap();
        std::fs::remove_dir(local).unwrap();
    }

    #[test]
    fn translation_review_details_and_manual_edit_are_bound_to_the_finished_download() {
        use crate::polish::{Line,ReviewReason};
        use crate::review_details::{ReviewCue,PendingReview};
        let local=std::env::temp_dir().join(format!("sd-download-review-{:032x}",rand::random::<u128>()));
        std::fs::create_dir(&local).unwrap();
        let video=local.join("fictional.mp4");
        let other=local.join("unrelated.mp4");
        let output=local.join("fictional.zh.ass");
        let original="Header\r\nDialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,初译\r\nDialogue: 0,0:00:03.00,0:00:04.00,Default,,0,0,0,,保留\r\n";
        std::fs::write(&output,original).unwrap();
        let pending=PendingReview { language:"zh".into(), terms:String::new(), cues:vec![ReviewCue {
            number:1,initial:Line{start:1000,end:2000,zh:"初译".into(),en:String::new()},
            source:"TEST_PRIVATE_SUBTITLE".into(),before:vec![],after:vec![],reason:ReviewReason::EmptyTranslation,
        }] };
        let key=review_details::save(&local,&output,pending).unwrap();
        let row_id="kernel-test-id";
        let record=Record{video:video.clone(),output:output.clone(),action:SubtitleAction::Chinese,proofread_key:None,
            review_key:Some(key.clone()),review_skipped:1,proofread_skipped:0,details:Vec::new()};
        write(&local,row_id,&record).unwrap();
        let mut row:crate::api::Task=serde_json::from_str(r#"{"id":"kernel-test-id","status":"done"}"#).unwrap();
        hydrate(&local,&mut row,&video);
        let feed=serde_json::to_value(&row).unwrap();
        assert_eq!(feed["subtitleReview"]["canRead"],true);
        assert!(!feed.to_string().contains(&key));
        assert!(!feed.to_string().contains("TEST_PRIVATE_SUBTITLE"));
        assert!(review_rows(&local,row_id,&other,&||true).is_err());
        assert!(review_rows(&local,row_id,&video,&||false).is_err());
        let rows=review_rows(&local,row_id,&video,&||true).unwrap();
        assert_eq!(serde_json::to_value(rows).unwrap()[0]["source"],"TEST_PRIVATE_SUBTITLE");
        let edit=||ReviewAction::Edit{number:1,zh:Some("改好的译文".into()),en:None};
        assert!(change_review(&local,row_id,&video,"",edit(),&||false).is_err());
        assert_eq!(std::fs::read_to_string(&output).unwrap(),original);
        let corrected=change_review(&local,row_id,&video,"",edit(),&||true).unwrap();
        assert_eq!(corrected.passed,1);
        assert!(corrected.rows.is_empty());
        assert_eq!(std::fs::read_to_string(&output).unwrap(),original.replace("初译","改好的译文"));
        assert!(review_rows(&local,row_id,&video,&||true).is_err());
        let mut fresh:crate::api::Task=serde_json::from_str(r#"{"id":"kernel-test-id","status":"done"}"#).unwrap();
        hydrate(&local,&mut fresh,&video);
        assert!(fresh.subtitle_review.is_none());
        assert_eq!(fresh.polish.as_deref(),Some("已生成中文字幕"));
        let receipt=file(&local,row_id).unwrap();
        forget(&local,row_id);
        std::fs::remove_file(output).unwrap();
        std::fs::remove_dir(receipt.parent().unwrap()).unwrap();
        std::fs::remove_dir(local.join("subtitle-review")).unwrap();
        std::fs::remove_dir(local).unwrap();
    }

}
