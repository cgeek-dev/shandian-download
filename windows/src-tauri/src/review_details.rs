use crate::polish::{Line, ReviewReason};
use serde::{Serialize, Deserialize};
use std::{fs, io::Write, path::{Path, PathBuf}, sync::Mutex};

static REVIEW_WRITE: Mutex<()> = Mutex::new(());

#[derive(Serialize, Deserialize)]
pub(crate) struct ReviewCue {
    pub number: usize,
    pub initial: Line,
    pub source: String,
    pub before: Vec<String>,
    pub after: Vec<String>,
    pub reason: ReviewReason,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct PendingReview {
    pub language: String,
    pub terms: String,
    pub cues: Vec<ReviewCue>,
}

#[derive(Serialize, Deserialize)]
struct ReviewFile {
    output: PathBuf,
    pending: PendingReview,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReviewRow {
    number: usize,
    start_ms: u64,
    end_ms: u64,
    source: String,
    zh: String,
    en: String,
    reason: ReviewReason,
}

fn visible_rows(pending: &PendingReview) -> Vec<ReviewRow> {
    pending.cues.iter().map(|cue| ReviewRow {
        number: cue.number, start_ms: cue.initial.start, end_ms: cue.initial.end,
        source: cue.source.clone(), zh: cue.initial.zh.clone(), en: cue.initial.en.clone(), reason: cue.reason,
    }).collect()
}

fn receipt_path(local: &Path, key: &str) -> Result<PathBuf, String> {
    if key.len() != 32 || !key.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("无法识别复审记录".into());
    }
    Ok(local.join("subtitle-review").join(format!("{key}.json")))
}

pub(crate) fn save(local: &Path, output: &Path, pending: PendingReview) -> Result<String, String> {
    let key = format!("{:032x}", rand::random::<u128>());
    let file = receipt_path(local, &key)?;
    let result = (|| -> std::io::Result<()> {
        fs::create_dir_all(file.parent().unwrap())?;
        let data = serde_json::to_vec(&ReviewFile { output:output.to_owned(), pending }).map_err(std::io::Error::other)?;
        let mut writer = fs::OpenOptions::new().write(true).create_new(true).open(&file)?;
        if let Err(e) = writer.write_all(&data) {
            drop(writer);
            let _ = fs::remove_file(&file);
            return Err(e);
        }
        Ok(())
    })();
    result.map(|_| key).map_err(|_| "未能保存本机复审详情".into())
}

fn load(local: &Path, key: &str, output: &Path) -> Result<ReviewFile, String> {
    let raw = fs::read(receipt_path(local, key)?).map_err(|_| "找不到本机保存的复审详情")?;
    let record: ReviewFile = serde_json::from_slice(&raw).map_err(|_| "复审记录无法读取")?;
    if record.output != output { return Err("复审记录与当前字幕文件不匹配".into()); }
    Ok(record)
}

pub(crate) fn details(local: &Path, key: &str, output: &Path) -> Result<Vec<ReviewRow>, String> {
    Ok(visible_rows(&load(local,key,output)?.pending))
}

pub(crate) fn discard(local: &Path, key: &str, output: &Path) -> Result<(), String> {
    load(local,key,output)?;
    fs::remove_file(receipt_path(local,key)?).map_err(|_| "未能移除旧复审记录".into())
}

fn display(language: &str, line: &Line, source: &str) -> (String,String) {
    use crate::polish::review_same_text;
    match language {
        "en" => (line.en.clone(),String::new()),
        "en-zh" => (line.en.clone(),line.zh.clone()),
        "original-zh" | "original-en" | "zh-original" | "en-original" => {
            let translated=if matches!(language,"original-en"|"en-original"){&line.en}else{&line.zh};
            if review_same_text(translated,source){return (if language.starts_with("original-"){source.into()}else{translated.clone()},String::new());}
            if language.starts_with("original-"){(source.into(),translated.clone())} else {(translated.clone(),source.into())}
        }
        _ => (line.zh.clone(),line.en.clone())
    }
}

fn event(line: &str) -> Option<(&str,&str,u64,u64,bool)> {
    if !line.trim_start().to_ascii_lowercase().starts_with("dialogue:"){ return None; }
    let mut parts = line.splitn(10,',');
    let head: Vec<_> = parts.by_ref().take(9).collect();
    let body = parts.next()?;
    let (start,end) = (crate::engine::ts_ms(head[1])?,crate::engine::ts_ms(head[2])?);
    Some((&line[..line.len()-body.len()],body,start,end,head[3].trim()=="Box"))
}

fn matching_event(row: &str, shown: &(String,String), line: &Line) -> bool {
    let Some((_,body,start,end,_))=event(row) else{return false;};
    let (first,second)=body.split_once("\\N").unwrap_or((body,""));
    start==line.start/10*10 && end==line.end/10*10
        && crate::engine::strip_tags(first).trim()==crate::engine::strip_tags(&shown.0).trim()
        && crate::engine::strip_tags(second).trim()==crate::engine::strip_tags(&shown.1).trim()
}

fn patch_event(row: &str, next: &(String,String), secondary_tag: &str) -> String {
    let (body_and_head,eol) = row.strip_suffix("\r\n").map(|s|(s,"\r\n"))
        .or_else(||row.strip_suffix('\n').map(|s|(s,"\n"))).unwrap_or((row,""));
    let (header,body,..)=event(body_and_head).unwrap();
    let (a,b)=body.split_once("\\N").unwrap_or((body,""));
    let tag=crate::polish::review_style_tag;
    let mut result=format!("{header}{}{}",tag(a),next.0);
    if !next.1.is_empty() {
        let secondary = if b.is_empty() { secondary_tag.to_string() } else {tag(b)};
        result.push_str(&format!("\\N{secondary}{}",next.1));
    }
    result.push_str(eol);
    result
}

fn retry_ass(text: &str, pending: &mut PendingReview, number: Option<usize>, mut retry: impl FnMut(&ReviewCue) -> Result<Line,ReviewReason>) -> (String,usize) {
    // Keep all original header, styles, line endings, untouched cues, and times.
    let source: Vec<_> = text.split_inclusive('\n').collect();
    let main: Vec<_> = source.iter().enumerate().filter_map(|(i,l)| event(l).filter(|e| !e.4).map(|_|i)).collect();
    let secondary_tag = main.iter().find_map(|&i| event(source[i])?.1.split_once("\\N")
        .map(|(_,b)| crate::polish::review_style_tag(b))).unwrap_or_default();
    let mut patches=std::collections::HashMap::new();
    let mut passed=0;
    let mut visited=0;
    let mut request_failed=false;
    let language=&pending.language;
    pending.cues.retain_mut(|cue| {
        if request_failed || visited >= 24 || number.is_some_and(|i| i!=cue.number) { return true; }
        visited+=1;
        let shown=display(language,&cue.initial,&cue.source);
        let Some(&row)=cue.number.checked_sub(1).and_then(|i| main.get(i)) else {
            cue.reason=ReviewReason::FileChanged;return true;
        };
        if !matching_event(source[row],&shown,&cue.initial) {
            cue.reason=ReviewReason::FileChanged;return true;
        }
        let revised=match retry(cue) {
            Ok(line)=>line,
            Err(reason)=>{cue.reason=reason;request_failed=reason==ReviewReason::Request;return true;},
        };
        let next=display(language,&revised,&cue.source);
        if next!=shown {
            patches.insert(row,patch_event(source[row],&next,&secondary_tag));
            if row>0 && event(source[row-1]).is_some_and(|e| e.4) && matching_event(source[row-1],&shown,&cue.initial) {
                patches.insert(row-1,patch_event(source[row-1],&next,&secondary_tag));
            }
        }
        passed+=1;
        false
    });
    let result=source.into_iter().enumerate().map(|(i,row)| patches.remove(&i).unwrap_or_else(||row.into())).collect::<Vec<_>>().concat();
    (result,passed)
}

#[derive(Serialize)]
pub(crate) struct ReviewRetryResult {
    pub(crate) key: Option<String>,
    pub(crate) passed: usize,
    pub(crate) rows: Vec<ReviewRow>,
}

pub(crate) fn retry(local:&Path, key:&str, output:&Path, preferred:&str, number:Option<usize>) -> Result<ReviewRetryResult,String> {
    retry_guarded(local,key,output,preferred,number,&||true,false)
}

pub(crate) fn retry_guarded(local:&Path,key:&str,output:&Path,preferred:&str,number:Option<usize>,
    active:&dyn Fn()->bool,keep_old:bool) -> Result<ReviewRetryResult,String> {
    let _guard=REVIEW_WRITE.try_lock().map_err(|_| "已有复审正在进行")?;
    if !active() { return Err("任务已改变，复审已取消".into()); }
    let mut record=load(local,key,output)?;
    if number.is_some_and(|n| !record.pending.cues.iter().any(|cue| cue.number==n)) {
        return Err("这句已不在待复审列表里".into());
    }
    if !output.extension().is_some_and(|e| e.eq_ignore_ascii_case("ass")) {
        return Err("只能复审已保存的 ASS 字幕".into());
    }
    crate::video_files::regular(output).map_err(|_| "找不到原字幕，未改动文件")?;
    let initial=fs::read_to_string(output).map_err(|_| "无法读取原字幕")?;
    let model=crate::subtitle_ai::model(local,preferred).ok_or("当前 AI 字幕服务不可用，请检查设置")?;
    let c=crate::polish::review_client(&model)?;
    let _lane=crate::polish::subtitle_model_lane(&model,||{})?;
    let title=output.file_stem().and_then(|s|s.to_str()).unwrap_or_default();
    let (zh,en)=match record.pending.language.as_str() {
        "zh-en"|"en-zh" => (true,true),
        "zh"|"zh-original"|"original-zh" => (true,false),
        "en"|"en-original"|"original-en" => (false,true),
        _=>return Err("无法识别复审字幕的语言组合".into()),
    };
    let terms=record.pending.terms.clone();
    let (updated,passed)=retry_ass(&initial,&mut record.pending,number,|cue| {
        crate::polish::retry_review_cue(&c,&model,title,&terms,cue,zh,en)
    });
    if !active() { return Err("任务已改变，复审已取消".into()); }
    finish(local,key,output,&initial,&updated,passed,record.pending,keep_old)
}

fn human_translation(language:&str, line:&Line, zh:Option<&str>, en:Option<&str>) -> Result<Line,String> {
    let (use_zh,use_en)=match language {
        "zh-en"|"en-zh"=>(true,true),
        "zh"|"zh-original"|"original-zh"=>(true,false),
        "en"|"en-original"|"original-en"=>(false,true),
        _=>return Err("无法识别这句字幕的语言组合".into()),
    };
    let one_line=|value:Option<&str>| -> Result<String,String> {
        let text=value.unwrap_or_default().trim();
        if text.is_empty() { return Err("译文不能为空".into()); }
        if text.chars().count()>4000 { return Err("这句译文太长".into()); }
        if text.chars().any(|ch| ch.is_control() || matches!(ch,'\u{2028}'|'\u{2029}')) ||
            ["\\N","\\n","\\h","{\\","-->"].iter().any(|tag| text.contains(tag)) {
            return Err("请填写单行纯文本，不要加入字幕控制符或时间码".into());
        }
        Ok(text.into())
    };
    Ok(Line{
        zh: if use_zh {one_line(zh)?} else {line.zh.clone()},
        en: if use_en {one_line(en)?} else {line.en.clone()},
        ..line.clone()
    })
}

pub(crate) fn edit(local:&Path,key:&str,output:&Path,number:usize,zh:Option<&str>,en:Option<&str>) -> Result<ReviewRetryResult,String> {
    edit_guarded(local,key,output,number,zh,en,&||true,false)
}

pub(crate) fn edit_guarded(local:&Path,key:&str,output:&Path,number:usize,zh:Option<&str>,en:Option<&str>,
    active:&dyn Fn()->bool,keep_old:bool) -> Result<ReviewRetryResult,String> {
    let _guard=REVIEW_WRITE.try_lock().map_err(|_| "已有字幕复审或校正在进行")?;
    if !active() { return Err("任务已改变，校正已取消".into()); }
    let mut record=load(local,key,output)?;
    crate::video_files::regular(output).map_err(|_| "找不到原字幕，未改动文件")?;
    let initial=fs::read_to_string(output).map_err(|_| "无法读取原字幕")?;
    let cue=record.pending.cues.iter().find(|cue|cue.number==number).ok_or("这句已不在待复审列表里")?;
    let corrected=human_translation(&record.pending.language,&cue.initial,zh,en)?;
    let (updated,passed)=retry_ass(&initial,&mut record.pending,Some(number),|_| Ok(corrected.clone()));
    if passed==0 { return Err("这一句已被外部修改，未覆盖现有字幕".into()); }
    if !active() { return Err("任务已改变，校正已取消".into()); }
    finish(local,key,output,&initial,&updated,passed,record.pending,keep_old)
}

fn finish(local:&Path,key:&str,output:&Path,initial:&str,updated:&str,passed:usize,pending:PendingReview,keep_old:bool) -> Result<ReviewRetryResult,String> {
    // Prepare the new details first. A failure in either save leaves the previous result usable.
    let rows=visible_rows(&pending);
    let next=if rows.is_empty(){None}else{Some(save(local,output,pending)?)};
    if updated!=initial {
        if let Err(e)=replace_ass(output,initial,updated) {
            if let Some(key)=&next { let _=discard(local,key,output); }
            return Err(e);
        }
    }
    if !keep_old { let _=discard(local,key,output); }
    Ok(ReviewRetryResult{key:next,passed,rows})
}

fn replace_ass(output:&Path, initial:&str, updated:&str) -> Result<(),String> {
    let temp=output.with_file_name(format!(".sd-review-{:016x}.tmp",rand::random::<u64>()));
    let mut file=fs::OpenOptions::new().write(true).create_new(true).open(&temp)
        .map_err(|_| "无法准备复审后的字幕，原字幕未改动")?;
    let written=file.write_all(updated.as_bytes()).and_then(|_|file.sync_all());
    drop(file);
    let result=written.map_err(|_|"无法写入复审结果").and_then(|_|{
        if fs::read_to_string(output).ok().as_deref()!=Some(initial) { return Err("字幕已被修改，未覆盖现有文件"); }
        use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING,MOVEFILE_WRITE_THROUGH};
        crate::baidu::move_file(&temp,output,MOVEFILE_REPLACE_EXISTING|MOVEFILE_WRITE_THROUGH).map_err(|_|"无法保存复审结果，原字幕未改动")
    });
    if result.is_err() { let _=fs::remove_file(&temp); }
    result.map_err(str::to_owned)
}


use crate::polish::{ProofreadSkipRange as SourceRange, ProofreadSkipReason as SourceReason};

#[derive(Serialize, Deserialize)]
pub(crate) struct PendingSource {
    output: PathBuf,
    mode: String,
    context: std::collections::BTreeMap<usize, Line>,
    anchors: std::collections::BTreeMap<usize, String>,
}

fn source_receipt_path(local: &Path, key: &str) -> Result<PathBuf, String> {
    let name = receipt_path(local, key)?;
    Ok(local.join("subtitle-source-review").join(name.file_name().unwrap()))
}

fn source_times(row: &str) -> Option<(u64, u64)> {
    event(row).map(|(_, _, start, end, _)| (start, end))
}

fn source_rows(text: &str) -> Vec<usize> {
    text.split_inclusive('\n').enumerate()
        .filter_map(|(i, row)| event(row).filter(|entry| !entry.4).map(|_| i)).collect()
}

fn source_anchor(row: &str) -> Option<String> {
    use sha2::{Digest, Sha256};
    let (_, body, start, end, _) = event(row)?;
    let body = crate::engine::strip_tags(body.trim_end_matches(['\r', '\n']));
    Some(format!("{:x}", Sha256::digest(format!("{start}:{end}:{body}"))))
}

pub(crate) fn save_source(local: &Path, output: &Path, mode: &str,
    context: std::collections::BTreeMap<usize, Line>,
) -> Option<String> {
    if context.is_empty() { return None; }
    let initial = fs::read_to_string(output).ok()?;
    let rows: Vec<_> = initial.split_inclusive('\n').collect();
    let main = source_rows(&initial);
    let anchors = context.keys().filter_map(|&n| {
        Some((n, source_anchor(rows[*main.get(n.checked_sub(1)?)?])?))
    }).collect();
    let data = serde_json::to_vec(&PendingSource {output:output.to_owned(), mode:mode.into(), context, anchors}).ok()?;
    if data.len() > 4 * 1024 * 1024 { return None; }
    let key = format!("{:032x}", rand::random::<u128>());
    let file = source_receipt_path(local, &key).ok()?;
    fs::create_dir_all(file.parent()?).ok()?;
    let mut writer = fs::OpenOptions::new().write(true).create_new(true).open(&file).ok()?;
    if writer.write_all(&data).is_err() { drop(writer); let _ = fs::remove_file(&file); return None; }
    Some(key)
}

fn load_source(local: &Path, key: &str, output: &Path) -> Result<PendingSource, String> {
    let path = source_receipt_path(local, key)?;
    let meta = crate::video_files::regular(&path).map_err(|_| "找不到本机原文校对记录")?;
    if meta.len() > 4 * 1024 * 1024 { return Err("原文校对记录过大".into()); }
    let data = fs::read(path).map_err(|_| "无法读取原文校对记录")?;
    let record: PendingSource = serde_json::from_slice(&data).map_err(|_| "原文校对记录无法读取")?;
    if record.output != output { return Err("校对记录与当前字幕不匹配".into()); }
    Ok(record)
}

pub(crate) fn discard_source(local: &Path, key: &str, output: &Path) -> Result<(), String> {
    load_source(local, key, output)?;
    fs::remove_file(source_receipt_path(local, key)?).map_err(|_| "未能移除旧原文校对记录".into())
}

fn source_mode(mode: &str) -> Option<(bool, bool, Option<bool>)> {
    // Third lane: Some(true) = source first, Some(false) = source second.
    Some(match mode {
        "original" => (false, false, Some(true)),
        "zh-original" => (true, false, Some(false)),
        "original-zh" => (true, false, Some(true)),
        "en-original" => (false, true, Some(false)),
        "original-en" => (false, true, Some(true)),
        "zh" => (true, false, None),
        "en" => (false, true, None),
        "zh-en" | "en-zh" => (true, true, None),
        _ => return None,
    })
}

fn visible_text(s: &str) -> String {
    crate::engine::strip_tags(s).trim().to_owned()
}

fn source_pair(row: &str) -> Option<(String, String)> {
    let (_, body, ..) = event(row.trim_end_matches(['\r','\n']))?;
    let (first,second) = body.split_once("\\N").unwrap_or((body,""));
    Some((visible_text(first), visible_text(second)))
}

fn legacy_source(row: &str, mode: &str) -> Option<Line> {
    let (_, _, source_first) = source_mode(mode)?;
    let (start,end) = source_times(row)?;
    let (first,second) = source_pair(row)?;
    let text = if mode == "original" {
        let (_, body, ..) = event(row.trim_end_matches(['\r','\n']))?;
        visible_text(body).replace("\\N", "\n")
    } else if source_first? && !second.is_empty() { first }
    else if source_first == Some(false) && !second.is_empty() { second }
    else { return None; };
    (!text.is_empty()).then(|| Line {start,end,zh:text,en:String::new()})
}

fn source_presented(s: &str) -> String {
    s.lines().map(str::trim).collect::<Vec<_>>().join(" ")
}

fn source_retry_parts(row: &str, mode: &str, before: &Line, corrected: &Line,
    context: &[Line], index: usize, number: usize,
    translate: &mut impl FnMut(&ReviewCue, bool, bool) -> Result<Line, ReviewReason>,
) -> Result<(String,String), SourceReason> {
    if source_times(row) != Some((before.start / 10 * 10, before.end / 10 * 10)) {
        return Err(SourceReason::UnmatchedSource);
    }
    let (zh,en,source_first) = source_mode(mode).ok_or(SourceReason::TranslationInvalid)?;
    if mode == "original" {
        let old = legacy_source(row,mode).ok_or(SourceReason::UnmatchedSource)?;
        if source_presented(&old.zh) != source_presented(&before.zh) { return Err(SourceReason::UnmatchedSource); }
        return Ok((corrected.zh.replace('\n',"\\N"),String::new()));
    }
    let (a,b) = source_pair(row).ok_or(SourceReason::UnmatchedSource)?;
    let old_source = source_presented(&before.zh);
    if let Some(first) = source_first {
        let visible = if first || b.is_empty() { &a } else { &b };
        if visible != &old_source { return Err(SourceReason::UnmatchedSource); }
    }
    let old_translation = match source_first {
        Some(true) if !b.is_empty() => &b,
        _ => &a,
    };
    let (initial_zh,initial_en) = match mode {
        "zh-en" => (a.clone(),b.clone()),
        "en-zh" => (b.clone(),a.clone()),
        _ => (if zh {old_translation.clone()} else {String::new()}, if en {old_translation.clone()} else {String::new()}),
    };
    let original = source_presented(&corrected.zh);
    let nearby = |lines: &[Line]| lines.iter().map(|cue| source_presented(&cue.zh)).collect();
    let cue = ReviewCue { number, initial:Line {zh:initial_zh,en:initial_en,..before.clone()},
        source:original.clone(), before:nearby(&context[index.saturating_sub(3)..index]),
        after:nearby(&context[index+1..(index+4).min(context.len())]), reason:ReviewReason::ReplyFormat };
    let next = translate(&cue,zh,en).map_err(|_| SourceReason::TranslationInvalid)?;
    Ok(match source_first {
        Some(first) => {
            let translated = if zh {next.zh} else {next.en};
            if translated == original { (original,String::new()) }
            else if first { (original,translated) } else { (translated,original) }
        }
        None if mode == "zh-en" => (next.zh,next.en),
        None if mode == "en-zh" => (next.en,next.zh),
        None => (if zh {next.zh} else {next.en},String::new()),
    })
}

fn source_remaining(first: usize, cues: &[Line], reasons: &[Option<SourceReason>]) -> Vec<SourceRange> {
    let mut out: Vec<SourceRange> = Vec::new();
    for (i,(cue,reason)) in cues.iter().zip(reasons).enumerate() {
        let Some(reason) = *reason else { continue; };
        let number = first + i;
        if let Some(span) = out.last_mut().filter(|span| span.last + 1 == number && span.reason == reason) {
            span.last = number;
            span.start_ms = span.start_ms.min(cue.start);
            span.end_ms = span.end_ms.max(cue.end);
        } else {
            out.push(SourceRange {first:number,last:number,start_ms:cue.start,end_ms:cue.end,reason});
        }
    }
    out
}

#[derive(Debug, Serialize)]
pub(crate) struct SourceRetryResult {
    passed: usize,
    changed: usize,
    pub(crate) details: Vec<SourceRange>,
}

fn retry_source_ass(initial: &str, mode: &str, span: &SourceRange, pending: Option<&PendingSource>,
    blocked: &std::collections::HashSet<usize>,
    mut proofread: impl FnMut(&mut [Line], std::ops::Range<usize>) -> Vec<SourceRange>,
    mut translate: impl FnMut(&ReviewCue, bool, bool) -> Result<Line, ReviewReason>,
) -> Result<(String, SourceRetryResult), String> {
    let rows: Vec<_> = initial.split_inclusive('\n').collect();
    let main = source_rows(initial);
    let start = span.first.checked_sub(1).ok_or("该段字幕编号无效")?;
    if span.last <= start || span.last > main.len() || span.last - start > 24_000 {
        return Err("该段字幕位置已变化，未改动文件".into());
    }
    let can_legacy = source_mode(mode).and_then(|what|what.2).is_some();
    if pending.is_none() && !can_legacy { return Err("旧任务未留存原文，无法只重试这一段".into()); }
    let window_start = start.saturating_sub(3);
    let picked_end = (start + 20).min(span.last);
    let window_end = (picked_end + 3).min(main.len());
    let lookup = |i:usize| {
        if let Some(record)=pending { record.context.get(&(i+1)).cloned() }
        else { legacy_source(rows[main[i]],mode) }
    };
    // Check the range is still anchored to its recorded subtitle timing, including legacy tasks.
    let mut first_time = u64::MAX; let mut last_time = 0;
    for &r in &main[start..span.last] {
        let (a,b) = source_times(rows[r]).ok_or("原字幕无法定位")?;
        first_time = first_time.min(a); last_time = last_time.max(b);
    }
    if first_time != span.start_ms / 10 * 10 || last_time != span.end_ms / 10 * 10 {
        return Err("这段字幕的时间轴已变化，未改动文件".into());
    }
    let before: Vec<_> = (window_start..window_end).map(|i| lookup(i).unwrap_or(Line {
        start:0,end:0,zh:String::new(),en:String::new(),
    })).collect();
    let selected = start-window_start..picked_end-window_start;
    // Validate before sending any lines to the model.
    for i in start..picked_end {
        let row = rows[main[i]];
        let cue = &before[i-window_start];
        if cue.zh.is_empty() || source_times(row) != Some((cue.start/10*10,cue.end/10*10)) {
            return Err("成品字幕中无法准确找到这一段的原文，未改动文件".into());
        }
        if let Some(record)=pending {
            if source_anchor(row).as_ref() != record.anchors.get(&(i+1)) {
                return Err("这段字幕已被修改，未覆盖现有文字".into());
            }
        }
    }
    let mut revised = before.clone();
    let errors = proofread(&mut revised, selected.clone());
    let mut failed = vec![None; selected.len()];
    for error in errors {
        for n in error.first..=error.last {
            if let Some(slot) = n.checked_sub(1+selected.start).and_then(|i| failed.get_mut(i)) { *slot=Some(error.reason); }
        }
    }
    let secondary_tag = main.iter().find_map(|&i| event(rows[i])?.1.split_once("\\N")
        .map(|(_,b)| crate::polish::review_style_tag(b))).unwrap_or_default();
    let mut patches = std::collections::HashMap::new();
    let mut changed=0;
    for (relative, i) in selected.clone().enumerate() {
        if failed[relative].is_some() || before[i].zh == revised[i].zh { continue; }
        let absolute = i + window_start;
        if blocked.contains(&(absolute + 1)) { failed[relative]=Some(SourceReason::TranslationPending);continue; }
        let row = main[absolute];
        let next = match source_retry_parts(rows[row],mode,&before[i],&revised[i],&revised,i,absolute+1,&mut translate) {
            Ok(parts) => parts,
            Err(reason) => { failed[relative]=Some(reason); continue; }
        };
        patches.insert(row,patch_event(rows[row],&next,&secondary_tag));
        if row>0 && event(rows[row-1]).is_some_and(|e| e.4)
            && source_anchor(rows[row-1]) == source_anchor(rows[row])
        { patches.insert(row-1,patch_event(rows[row-1],&next,&secondary_tag)); }
        changed += 1;
    }
    let mut details = source_remaining(span.first,&before[selected.clone()],&failed);
    if picked_end < span.last {
        let (a,b) = main[picked_end..span.last].iter().filter_map(|&i| source_times(rows[i]))
            .fold((u64::MAX,0), |(lo,hi),(a,b)| (lo.min(a),hi.max(b)));
        details.push(SourceRange {first:picked_end+1,last:span.last,start_ms:a,end_ms:b,reason:span.reason});
    }
    let passed = failed.iter().filter(|r|r.is_none()).count();
    let text = rows.iter().enumerate().map(|(i,row)| patches.remove(&i).unwrap_or_else(|| (*row).into())).collect::<Vec<_>>().concat();
    Ok((text,SourceRetryResult{passed,changed,details}))
}

pub(crate) fn retry_source(local:&Path, output:&Path, video:&Path, mode:&str, key:Option<&str>,
    review_key:Option<&str>, preferred:&str, span:SourceRange,
) -> Result<SourceRetryResult,String> {
    retry_source_guarded(local,output,video,mode,key,review_key,preferred,span,&||true)
}

pub(crate) fn retry_source_guarded(local:&Path, output:&Path, video:&Path, mode:&str, key:Option<&str>,
    review_key:Option<&str>, preferred:&str, span:SourceRange, active:&dyn Fn()->bool,
) -> Result<SourceRetryResult,String> {
    let _guard = REVIEW_WRITE.try_lock().map_err(|_| "已有字幕校对或复审在进行")?;
    if !active() { return Err("任务已改变，校对已取消".into()); }
    let tail = output.file_name().and_then(|name|name.to_str()).and_then(|name| {
        name.strip_prefix(video.file_stem()?.to_str()?)?.strip_prefix('.')
    });
    if output.parent()!=video.parent() || !output.is_absolute() || !output.extension().is_some_and(|ext|ext.eq_ignore_ascii_case("ass"))
        || !tail.is_some_and(|tail| crate::video_files::is_subtitle_tail(tail) || crate::video_files::numbered_ass_tail(tail).is_some())
    { return Err("找不到任务对应的 ASS 字幕，未改动文件".into()); }
    let metadata = crate::video_files::regular(output).map_err(|_| "找不到已生成字幕，未改动文件")?;
    if metadata.len() > 8 * 1024 * 1024 { return Err("ASS 字幕过大，无法局部校对".into()); }
    let original = fs::read_to_string(output).map_err(|_| "无法读取已生成字幕")?;
    let pending = key.map(|key|load_source(local,key,output)).transpose()?;
    if pending.as_ref().is_some_and(|r|r.mode != mode) { return Err("字幕语言组合已改变，未改动文件".into()); }
    let blocked = match review_key {
        Some(key) => load(local,key,output)?.pending.cues.into_iter().map(|cue|cue.number).collect(),
        None => std::collections::HashSet::new(),
    };
    let model = crate::subtitle_ai::model(local,preferred).ok_or("当前 AI 字幕服务不可用，请检查设置")?;
    let client = crate::polish::proofread_client(&model)?;
    let _lane = crate::polish::subtitle_model_lane(&model,||{})?;
    let (text, result)=retry_source_ass(&original,mode,&span,pending.as_ref(),&blocked,
        |lines,range| crate::polish::retry_source_range(&client,&model,lines,range),
        |cue,zh,en| crate::polish::retry_review_cue(&client,&model,"","",cue,zh,en))?;
    if !active() { return Err("任务已改变，校对已取消".into()); }
    if text!=original { replace_ass(output,&original,&text)?; }
    Ok(result)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_manual_edit_requires_plain_text_but_does_not_call_a_model() {
        let prev=Line{start:101,end:2900,zh:"示例".into(),en:"Example".into()};
        let corrected=human_translation("zh-en",&prev,Some("译文内容"),Some("Edited line")).unwrap();
        assert_eq!((corrected.zh.as_str(),corrected.en.as_str(),corrected.start,corrected.end),
            ("译文内容","Edited line",prev.start,prev.end));
        // The user may intentionally retain the original-language cue.
        assert_eq!(human_translation("zh",&prev,Some("The original may be kept"),None).unwrap().zh,"The original may be kept");
        for invalid in ["","two\nlines","{\\b0}style","00:00:03 --> 00:00:04"] {
            assert!(human_translation("zh",&prev,Some(invalid),None).is_err());
        }
    }

    #[test]
    fn review_retry_never_replaces_a_concurrently_changed_subtitle() {
        let folder=std::env::temp_dir().join(format!("shandian-review-test-{:016x}",rand::random::<u64>()));
        fs::create_dir(&folder).unwrap();
        let sub=folder.join("fixture.ass");
        fs::write(&sub,"user edit").unwrap();
        assert!(replace_ass(&sub,"old source","reviewed").is_err());
        assert_eq!(fs::read_to_string(&sub).unwrap(),"user edit");
        assert_eq!(fs::read_dir(&folder).unwrap().count(),1);
        replace_ass(&sub,"user edit","reviewed").unwrap();
        assert_eq!(fs::read_to_string(&sub).unwrap(),"reviewed");
        fs::remove_file(sub).unwrap();
        fs::remove_dir(folder).unwrap();
    }

    #[test]
    fn review_retry_preserves_rest_styling_and_only_passed_cues() {
        let text="Header\r\nDialogue: 0,0:00:01.00,0:00:02.00,Box,,0,0,0,,{\\b1}初译\\N{\\fs12}Hello\r\nDialogue: 1,0:00:01.00,0:00:02.00,Default,,0,0,0,,{\\b1}初译\\N{\\fs12}Hello\r\nDialogue: 0,0:00:03.00,0:00:04.00,Default,,0,0,0,,不用改\\NKeep\r\n";
        let mut pending=PendingReview{language:"zh-en".into(),terms:String::new(),cues:vec![ReviewCue{
            number:1,initial:Line{start:1001,end:2000,zh:"初译".into(),en:"Hello".into()},source:"Hello".into(),
            before:vec![],after:vec![],reason:ReviewReason::EmptyTranslation
        }, ReviewCue{
            number:2,initial:Line{start:3000,end:4000,zh:"不用改".into(),en:"Keep".into()},source:"Keep".into(),
            before:vec![],after:vec![],reason:ReviewReason::WrongField
        }]};
        let (now,count)=retry_ass(text,&mut pending,Some(1),|row|{
            assert_eq!(row.number,1);Ok(Line{zh:"你好".into(),..row.initial.clone()})
        });
        assert_eq!(count,1);
        assert_eq!(now,text.replace("初译","你好"));
        assert_eq!(pending.cues.len(),1);
        let replaced=now.replace("不用改","用户手改");
        let (again,count)=retry_ass(&replaced,&mut pending,None,|_|panic!("must not call AI on edited cue"));
        assert_eq!((again,count),(replaced,0));
        assert_eq!(pending.cues[0].reason,ReviewReason::FileChanged);
    }
}

#[cfg(test)]
mod source_retry_tests {
    use super::*;
    use std::collections::HashSet;

    fn bilingual(start: u64, stop: u64, main: &str, sub: &str, style: &str) -> String {
        format!("Dialogue: 0,{},{},{style},,0,0,0,,{{\\fs34}}{main}\\N{{\\fs27}}{sub}\r\n",
            crate::engine::ass_time(start),crate::engine::ass_time(stop))
    }
    fn span(first:usize,last:usize,start:u64,end:u64) -> SourceRange {
        SourceRange{first,last,start_ms:start,end_ms:end,reason:SourceReason::InvalidReply}
    }

    #[test]
    fn source_retry_legacy_exact_range_updates_only_selected_events() {
        let header = "[Script Info]\r\nTitle: Example\r\n[Events]\r\n";
        let outside = bilingual(0,600,"上文","First line.","Default");
        let tail = bilingual(2600,3100,"末句","Last line.","Default");
        let chosen = bilingual(1100,2400,"面条","The noodels.","Default");
        let boxrow = bilingual(1100,2400,"面条","The noodels.","Box");
        let input = format!("{header}{outside}{boxrow}{chosen}{tail}");
        let (out,result)=retry_source_ass(&input,"zh-original",&span(2,2,1100,2400),None,&HashSet::new(),
            |cues,range| {
                assert_eq!(range,1..2);
                assert_eq!(cues.iter().map(|r|r.zh.as_str()).collect::<Vec<_>>(),
                    vec!["First line.","The noodels.","Last line."]);
                cues[range.start].zh="The noodles.".into();
                vec![]
            },
            |cue,zh,en| {
                assert!(zh && !en);
                assert_eq!(cue.number,2);
                assert_eq!(cue.source,"The noodles.");
                assert_eq!(cue.before,["First line."]);
                Ok(Line{zh:"是面条。".into(),..cue.initial.clone()})
            }).unwrap();
        assert_eq!((result.passed,result.changed),(1,1));
        assert!(result.details.is_empty());
        assert_eq!(out,format!("{header}{outside}{}{}{tail}",
            bilingual(1100,2400,"是面条。","The noodles.","Box"),
            bilingual(1100,2400,"是面条。","The noodles.","Default")));
    }

    #[test]
    fn source_retry_mixed_replies_preserve_unapproved_cues_and_precise_reasons() {
        let initial = format!("{}{}{}", bilingual(0,500,"中文一","First.","Default"),
            bilingual(1000,1500,"中文二","Second.","Default"), bilingual(2000,2500,"中文三","Third.","Default"));
        let (out,result) = retry_source_ass(&initial,"zh-original",&span(1,3,0,2500),None,&HashSet::new(),
            |lines,_| {lines[1].zh="Second corrected.".into();
                vec![SourceRange{reason:SourceReason::DuplicateNumber,..span(3,3,2000,2500)}]},
            |_,_,_| Err(ReviewReason::Request)).unwrap();
        assert_eq!(out,initial);
        assert_eq!((result.passed,result.changed),(1,0));
        assert_eq!(result.details.iter().map(|r|(r.first,r.reason)).collect::<Vec<_>>(),
            vec![(2,SourceReason::TranslationInvalid),(3,SourceReason::DuplicateNumber)]);
    }

    #[test]
    fn source_retry_does_not_send_changed_output_or_hidden_legacy_source() {
        let initial=bilingual(1000,2000,"译文","Translation","Default");
        let selected=span(1,1,1000,2000);
        let never = |_:&mut [Line],_:std::ops::Range<usize>| -> Vec<SourceRange> { panic!("unexpected model call") };
        let translate=|_:&ReviewCue,_:bool,_:bool| -> Result<Line,ReviewReason> {panic!("unexpected translation")};
        assert!(retry_source_ass(&initial,"zh-en",&selected,None,&HashSet::new(),never,translate).is_err());
        let mut record=PendingSource {output:PathBuf::new(),mode:"zh-en".into(),
            context:[(1,Line{start:1000,end:2000,zh:"Original".into(),en:String::new()})].into_iter().collect(),
            anchors:[(1,"stale".into())].into_iter().collect()};
        assert!(retry_source_ass(&initial,"zh-en",&selected,Some(&record),&HashSet::new(),never,translate).is_err());
        record.anchors.insert(1,source_anchor(&initial).unwrap());
        let (_,result)=retry_source_ass(&initial,"zh-en",&selected,Some(&record),&HashSet::new(),
            |list,_| {assert_eq!(list[0].zh,"Original");vec![]},translate).unwrap();
        assert_eq!((result.passed,result.changed),(1,0));
    }

    #[test]
    fn source_retry_keeps_pending_translation_rows_and_caps_long_range() {
        let initial=(1..=24).map(|n|bilingual(n*1000,n*1000+500,"译文","Original","Default")).collect::<String>();
        let (out,result)=retry_source_ass(&initial,"zh-original",&span(1,24,1000,24500),None,&HashSet::from([1]),
            |cues,range| {
                assert_eq!(range,0..20);
                cues[0].zh="Corrected.".into();
                vec![]
            }, |_,_,_| panic!("pending translation must remain untouched")).unwrap();
        assert_eq!(out,initial);
        assert_eq!((result.passed,result.changed),(19,0));
        assert_eq!(result.details[0].reason,SourceReason::TranslationPending);
        assert_eq!((result.details[1].first,result.details[1].last,result.details[1].start_ms),(21,24,21000));
    }

}
