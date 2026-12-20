//! Native transfer for the FFmpeg bootstrap. Distinct releases never share a
//! partial file. A mirror may continue a partial only if it is bound to the
//! same official SHA-256 and length, and the whole file is hashed before use.
use reqwest::{header, Client, StatusCode, Url};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use crate::asset_http::{self, IDLE_TIMEOUT, SLOW_BPS, SLOW_FOR, SWITCH_REMAINING};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Release {
    pub size: u64,
    pub sha256: String,
}

pub(crate) struct Route {
    pub origin: &'static str,
    pub label: &'static str,
    pub part: PathBuf,
    pub release: Option<Release>,
    pub mirror_enabled: bool,
}

#[derive(Debug, PartialEq)]
enum TransferError {
    Retry(String),
}

impl TransferError {
    fn detail(self) -> String {
        match self { Self::Retry(s)=>s }
    }
}

#[derive(Serialize, Deserialize)]
struct Marker {
    total: u64,
    etag: Option<String>,
    sha256: Option<String>,
}

fn marker_path(part: &Path) -> PathBuf { part.with_extension("resume.json") }

pub(crate) fn clear(part: &Path) {
    let _ = fs::remove_file(part);
    let _ = fs::remove_file(marker_path(part));
}

fn load_marker(route: &Route, max: u64) -> Option<(u64, Marker)> {
    let meta = fs::metadata(marker_path(&route.part)).ok()?;
    if meta.len() > 2048 { return None; }
    let marker: Marker = serde_json::from_slice(&fs::read(marker_path(&route.part)).ok()?).ok()?;
    let size = fs::metadata(&route.part).ok()?.len();
    let matches = match &route.release {
        Some(release) => marker.total == release.size && marker.sha256.as_deref() == Some(&release.sha256),
        None => marker.sha256.is_none() && marker.etag.as_ref().is_some_and(|tag| {
            let mut headers = header::HeaderMap::new();
            let Ok(value) = header::HeaderValue::from_str(tag) else { return false; };
            headers.insert(header::ETAG,value);
            asset_http::strong_etag(&headers).is_some()
        }),
    };
    (matches && size > 0 && size <= marker.total && marker.total <= max).then_some((size, marker))
}

fn path_and_host(url: &Url, gyan: bool) -> bool {
    url.scheme()=="https" && url.username().is_empty() && url.password().is_none() && url.port().is_none()
        && if gyan {
            matches!(url.host_str(),Some("www.gyan.dev"|"gyan.dev"))
        } else {
            matches!(url.host_str(),Some("github.com"|"release-assets.githubusercontent.com"|"objects.githubusercontent.com"|"github-releases.githubusercontent.com"))
        }
}

fn client(route: &Route, mirror: bool) -> Result<Client, String> {
    let gyan = Url::parse(route.origin).ok().is_some_and(|u| matches!(u.host_str(),Some("www.gyan.dev"|"gyan.dev")));
    let origin = Url::parse(route.origin).map_err(|_|"工具下载配置无效")?;
    let mut builder = Client::builder().https_only(true)
        .connect_timeout(Duration::from_secs(8)).timeout(Duration::from_secs(15*60))
        .user_agent(crate::settings::user_agent())
        .redirect(reqwest::redirect::Policy::custom(move |a| {
            let next = a.url();
            let same_host = mirror && a.previous().first().is_some_and(|first| {
                next.scheme()=="https" && next.username().is_empty() && next.password().is_none()
                    && next.port().is_none() && first.host_str()==next.host_str()
            });
            if a.previous().len()<5 && (path_and_host(next,gyan) || same_host) { a.follow() } else { a.stop() }
        }));
    if mirror {
        builder = builder.no_proxy();
    } else if let Some(proxy) = crate::proxy::url_for(origin.as_str()).and_then(|v| reqwest::Proxy::all(v).ok()) {
        builder = builder.proxy(proxy);
    }
    builder.build().map_err(|_| "无法建立工具下载连接".into())
}

async fn open(
    client: &Client, url: &str, offset: u64, validator: Option<&str>,
) -> Result<reqwest::Response, TransferError> {
    let mut request = client.get(url).header(header::ACCEPT_ENCODING,"identity");
    if offset != 0 {
        request = request.header(header::RANGE,format!("bytes={offset}-"));
        if let Some(tag) = validator { request = request.header(header::IF_RANGE,tag); }
    }
    tokio::time::timeout(Duration::from_secs(15),request.send()).await
        .map_err(|_|TransferError::Retry("连接下载源超时".into()))?
        .map_err(|_|TransferError::Retry("无法连接下载源".into()))
}

fn verify(part: &Path, size: u64, release: Option<&Release>) -> Result<(), String> {
    if size==0 { return Err("下载源未返回文件".into()); }
    if let Some(release) = release {
        let mut f=File::open(part).map_err(|_|"无法打开临时组件")?;
        let mut hash=Sha256::new();
        if io::copy(&mut f,&mut hash).map_err(|_|"无法校验临时组件")? != release.size
            || !format!("{:x}",hash.finalize()).eq_ignore_ascii_case(&release.sha256)
        {
            return Err("组件 SHA-256 校验失败，未安装".into());
        }
    }
    Ok(())
}

pub(crate) fn download(
    route: &Route, max: u64, report: impl Fn(u64, u64, String),
) -> Result<u64, String> {
    let direct=client(route,false)?;
    let mirror=route.release.as_ref().filter(|_|route.mirror_enabled)
        .map(|_|client(route,true)).transpose()?;
    tauri::async_runtime::block_on(async {
        run(route,max,&report,&direct,mirror.as_ref(), &|origin, size| async move { crate::ghmirror::pick_component_mirror(&origin, size).await }).await
    })
}

async fn run<Pick, Fut>(
    route: &Route, max: u64, report: &impl Fn(u64,u64,String), direct: &Client, mirror_client: Option<&Client>,
    pick: &Pick,
) -> Result<u64, String>
where
    Pick: Fn(String,u64)->Fut,
    Fut: std::future::Future<Output=Option<(String,u64)>> + Send + 'static,
{
    let mut last = "无法下载工具，请重试".to_owned();
    let mut picked = false;
    let mut mirror_url: Option<String> = None;
    let mut prefer_mirror = false;
    for _ in 0..3 {
        let mut active=load_marker(route,max);
        if let Some((size, marker))=&active {
            if *size==marker.total {
                match verify(&route.part,*size,route.release.as_ref()) {
                    Ok(())=>return Ok(*size),
                    Err(_) => { clear(&route.part); active=None; }
                }
            }
        }
        let mut bytes=active.as_ref().map_or(0,|v|v.0);
        let mut known=route.release.as_ref().map(|a|a.size)
            .or_else(||active.as_ref().map(|(_,m)|m.total));
        let mut validator=active.as_ref().and_then(|(_,m)|m.etag.clone());
        let mut on_mirror=prefer_mirror && mirror_url.is_some() && mirror_client.is_some();
        prefer_mirror=false;
        report(bytes,known.unwrap_or(0),format!("{} · {}",if bytes>0 {"正在续传"} else {"正在连接"},route.label));
        let attempt = if on_mirror {
            open(mirror_client.unwrap(),mirror_url.as_deref().unwrap(),bytes,None).await
        } else {
            open(direct,route.origin,bytes,validator.as_deref()).await
        };

        let mut response = match attempt {
            Ok(r) if !matches!(r.status(), StatusCode::OK | StatusCode::PARTIAL_CONTENT) => {
                last=format!("下载返回 HTTP {}",r.status().as_u16());
                if r.status()==StatusCode::RANGE_NOT_SATISFIABLE && bytes>0 {
                    clear(&route.part);
                    continue;
                }
                None
            }
            Ok(r)=>Some(r),
            Err(error) => { last=error.detail(); None }
        };
        if response.is_none() {
            if on_mirror { continue; }
            if let (Some(client),Some(release))=(mirror_client, route.release.as_ref()) {
                if !picked {
                    picked=true;
                    report(bytes,release.size,"正在核对备用线路".into());
                    mirror_url=pick(route.origin.to_owned(),release.size).await.map(|(url,_)|url);
                }
                if let Some(url)=mirror_url.as_ref() {
                    response=open(client,url,bytes,None).await.ok();
                    on_mirror=response.is_some();
                }
            }
        }
        let Some(mut response)=response else { continue; };
        if bytes!=0 && response.status()==StatusCode::OK {
            // If-Range failed, or this server ignores ranges. A full 200 may
            // replace the partial, but must never be appended to it.
            bytes=0;
            known=route.release.as_ref().map(|a|a.size);
            validator=None;
        }
        let total=match asset_http::response_total(
            response.status(), response.headers(), response.content_length(), bytes, known, max,
            if on_mirror { None } else { validator.as_deref() },
        ) {
            Ok(v)=>v,
            Err(details)=>{
                last=details;
                if bytes>0 { clear(&route.part); }
                continue;
            }
        };
        let mut options=OpenOptions::new();
        options.write(true).create(true);
        if bytes==0 { options.truncate(true); } else { options.append(true); }
        let mut file=options.open(&route.part).map_err(|_|"无法写入临时组件")?;
        if bytes==0 {
            // Reset identity before accepting bytes from a new response.
            let _=fs::remove_file(marker_path(&route.part));
            let etag=if on_mirror || route.release.is_some() { None } else {
                asset_http::strong_etag(response.headers()).map(str::to_owned)
            };
            if let Some(total)=total.filter(|_|etag.is_some() || route.release.is_some()) {
                let marker=Marker{total,etag,sha256:route.release.as_ref().map(|x|x.sha256.clone())};
                if let Ok(json)=serde_json::to_vec(&marker) {
                    let _=fs::write(marker_path(&route.part),json);
                }
            }
        }
        let mut read_at=Instant::now();
        let mut speed_at=read_at;
        let mut speed_bytes=bytes;
        let mut status_at=read_at;
        let mut probe: Option<tokio::task::JoinHandle<Option<(String,u64)>>> = None;
        let mut done=false;
        report(bytes,total.unwrap_or(0),format!("正在下载 · {}",if on_mirror {"备用线路"}else{route.label}));
        loop {
            match tokio::time::timeout(Duration::from_secs(1),response.chunk()).await {
                Ok(Ok(Some(chunk))) if !chunk.is_empty() => {
                    bytes += chunk.len() as u64;
                    if bytes>max || total.is_some_and(|n|bytes>n) {
                        last="工具大小超出预期".into();
                        drop(file);
                        clear(&route.part);
                        if let Some(probe)=probe {probe.abort();}
                        return Err(last);
                    }
                    file.write_all(&chunk).map_err(|_|"写入工具文件失败")?;
                    read_at=Instant::now();
                }
                Ok(Ok(None)) => {
                    done=total.map_or(true,|total|bytes==total);
                    if !done {last="下载中断，可重试续传".into();}
                    break;
                }
                Ok(Err(_)) => {
                    last="下载中断，可重试续传".into();
                    break;
                }
                _ if read_at.elapsed()>=IDLE_TIMEOUT => {
                    last="下载空闲超时，可重试续传".into();
                    break;
                }
                _=>{}
            }
            if status_at.elapsed()>=Duration::from_millis(300) {
                report(bytes,total.unwrap_or(0),format!("正在下载 · {}",if on_mirror {"备用线路"}else{route.label}));
                status_at=Instant::now();
            }
            let remaining=total.unwrap_or(0).saturating_sub(bytes);
            let elapsed=speed_at.elapsed();
            let speed=(bytes-speed_bytes)*1000/elapsed.as_millis().max(1) as u64;
            if elapsed>=SLOW_FOR {
                if !on_mirror && !picked && mirror_client.is_some()
                    && remaining>=SWITCH_REMAINING && speed<SLOW_BPS
                {
                    if let Some(release)=route.release.as_ref() {
                        picked=true;
                        probe=Some(tokio::spawn(pick(route.origin.to_owned(),release.size)));
                    }
                }
                speed_at=Instant::now();
                speed_bytes=bytes;
            }
            if probe.as_ref().is_some_and(|task|task.is_finished()) {
                if let Ok(Some((url,measured)))=probe.take().unwrap().await {
                    mirror_url=Some(url.clone());
                    if remaining>=SWITCH_REMAINING && crate::ghmirror::material_gain(speed,measured) {
                        if let Ok(next)=open(mirror_client.unwrap(),&url,bytes,None).await {
                            if asset_http::response_total(next.status(),next.headers(),next.content_length(),bytes,total,max,None).is_ok() {
                                report(bytes,total.unwrap_or(0),"已切换到较快线路，接着下载".into());
                                response=next;
                                on_mirror=true;
                                read_at=Instant::now();
                            }
                        }
                    }
                }
            }
        }
        if let Some(probe)=probe {
            // If the active connection died during measured discovery, finish
            // the bounded probe and then resume; don't re-request the dead link.
            if done {probe.abort();} else if let Ok(Some((url,_)))=probe.await {
                mirror_url=Some(url);
                prefer_mirror=true;
            }
        }
        file.sync_all().map_err(|_|"无法保存下载进度")?;
        drop(file);
        if done {
            report(bytes,total.unwrap_or(bytes),"正在校验组件".into());
            match verify(&route.part,bytes,route.release.as_ref()) {
                Ok(()) => return Ok(bytes),
                Err(details) => { last=details; clear(&route.part); if on_mirror { mirror_url=None; picked=true; } }
            }
        } else if load_marker(route,max).is_none() {
            clear(&route.part);
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, io::{BufRead,BufReader}, net::TcpListener,
        sync::{Arc,Mutex}, thread};
    
    fn fixture(replies: Vec<(String, Vec<u8>)>) -> (&'static str, Arc<Mutex<Vec<String>>>, thread::JoinHandle<()>) {
        fixture_with_timeout(replies, Duration::from_secs(6))
    }

    fn fixture_with_timeout(replies: Vec<(String, Vec<u8>)>, timeout: Duration) -> (&'static str, Arc<Mutex<Vec<String>>>, thread::JoinHandle<()>) {
        let server=TcpListener::bind(("127.0.0.1",0)).unwrap();
        let origin: &'static str=Box::leak(format!("http://{}/file",server.local_addr().unwrap()).into_boxed_str());
        server.set_nonblocking(true).unwrap();
        let seen=Arc::new(Mutex::new(vec![]));
        let observed=seen.clone();
        let worker=thread::spawn(move || {
            for (headers,body) in replies {
                let until=Instant::now()+timeout;
                let mut s=loop {
                    match server.accept() {
                        Ok((s,_))=>break s,
                        Err(error) if error.kind()==io::ErrorKind::WouldBlock && Instant::now()<until=>thread::sleep(Duration::from_millis(5)),
                        Err(error)=>panic!("fixture: {error}"),
                    }
                };
                s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut r=BufReader::new(&mut s);
                let mut request=String::new();
                loop {
                    let mut line=String::new();
                    if r.read_line(&mut line).unwrap()==0 || line=="\r\n" {break;}
                    request+=&line.to_ascii_lowercase();
                }
                observed.lock().unwrap().push(request);
                s.write_all(headers.as_bytes()).unwrap();
                if !body.is_empty() {s.write_all(&body).unwrap();}
                s.flush().unwrap();
                thread::sleep(Duration::from_millis(35));
            }
        });
        (origin,seen,worker)
    }
 
    fn response(status:&str, len:usize, extra:&str)->String {
        format!("HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {len}\r\n{extra}\r\n")
    }

    struct Temp(PathBuf);
    impl Temp {
        fn new()->Self {
            let p=std::env::temp_dir().join(format!("flash-transfer-test-{}",rand::random::<u64>()));
            fs::create_dir(&p).unwrap();
            Self(p)
        }
        fn route(&self,origin:&'static str,release:Option<Release>)->Route {
            Route{origin,label:"测试",part:self.0.join("component.part"),release,mirror_enabled:false}
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {clear(&self.0.join("component.part"));let _=fs::remove_dir(&self.0);}
    }

    fn with_client(route:&Route, report:&impl Fn(u64,u64,String))->Result<u64,String> {
        tauri::async_runtime::block_on(async{
            let client=Client::builder().no_proxy().connect_timeout(Duration::from_secs(2)).build().unwrap();
            run(route,2<<20,report,&client,None,&|_,_|std::future::ready(None)).await
        })
    }

    #[test]
    fn interrupted_real_http_resumes_exact_range_with_etag() {
        let source=(0..131072).map(|i|(i%251) as u8).collect::<Vec<_>>();
        let half=source.len()/2;
        let resume=format!("Content-Range: bytes {half}-{}/{}\r\nETag: \"v1\"\r\n",source.len()-1,source.len());
        let (url, requests, server)=fixture(vec![
            (response("200 OK",source.len(),"ETag: \"v1\"\r\n"),source[..half].to_vec()),
            (response("206 Partial Content",source.len()-half,&resume),source[half..].to_vec()),
        ]);
        let temp=Temp::new();
        let route=temp.route(url,None);
        let progress=RefCell::new(vec![]);
        assert_eq!(with_client(&route,&|n,total,_|progress.borrow_mut().push((n,total))).unwrap(), source.len() as u64);
        server.join().unwrap();
        assert_eq!(fs::read(&route.part).unwrap(),source);
        let requests=requests.lock().unwrap();
        assert!(!requests[0].contains("range:"));
        assert!(requests[1].contains(&format!("range: bytes={half}-")));
        assert!(requests[1].contains("if-range: \"v1\""));
        assert!(progress.borrow().contains(&(half as u64, source.len() as u64)));
    }

    #[test]
    fn full_200_after_range_replaces_changed_partial() {
        let old=vec![b'a';131072];
        let new=vec![b'b';134144];
        let (url,requests,server)=fixture(vec![
            (response("200 OK",old.len(),"ETag: \"a\"\r\n"),old[..65536].to_vec()),
            (response("200 OK",new.len(),"ETag: \"b\"\r\n"),new.clone()),
        ]);
        let temp=Temp::new();
        let route=temp.route(url,None);
        assert_eq!(with_client(&route,&|_,_,_|{}).unwrap(),new.len() as u64);
        server.join().unwrap();
        assert_eq!(fs::read(&route.part).unwrap(),new);
        assert!(requests.lock().unwrap()[1].contains("if-range: \"a\""));
    }

    #[test]
    fn wrong_206_or_etag_is_discarded_never_appended() {
        let prefix=vec![b'a';65536];
        let target=vec![b'b';131072];
        let (url,requests,server)=fixture(vec![
            (response("200 OK",target.len(),"ETag: \"a\"\r\n"),prefix),
            (response("206 Partial Content",65537,"Content-Range: bytes 65535-131071/131072\r\nETag: \"b\"\r\n"),vec![b'c';65537]),
            (response("200 OK",target.len(),"ETag: \"b\"\r\n"),target.clone()),
        ]);
        let temp=Temp::new();
        let route=temp.route(url,None);
        assert_eq!(with_client(&route,&|_,_,_|{}).unwrap(),target.len() as u64);
        server.join().unwrap();
        assert_eq!(fs::read(&route.part).unwrap(),target);
        assert!(!requests.lock().unwrap()[2].contains("range:"));
    }

    #[test]
    fn unknown_total_reports_indeterminate_and_checks_digest_when_known() {
        let target=b"toy content".to_vec();
        let (url,_,server)=fixture(vec![("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".into(),target.clone())]);
        let temp=Temp::new();
        let route=temp.route(url,None);
        let progress=RefCell::new(vec![]);
        assert_eq!(with_client(&route,&|n,total,_|progress.borrow_mut().push((n,total))).unwrap(),target.len() as u64);
        server.join().unwrap();
        assert_eq!(progress.borrow()[0],(0,0));
        assert_eq!(fs::read(&route.part).unwrap(),target);
        assert!(verify(&route.part,target.len() as u64,Some(&Release{size:target.len() as u64,sha256:"0".repeat(64)})).is_err());
    }


    #[test]
    fn verified_slow_link_switches_while_origin_is_still_open() {
        use std::sync::mpsc;
        let target=vec![b'x';9<<20];
        let prefix=4096;
        let server=TcpListener::bind(("127.0.0.1",0)).unwrap();
        let url=Box::leak(format!("http://{}/origin",server.local_addr().unwrap()).into_boxed_str());
        let (finished,wait)=mpsc::channel();
        let header=response("200 OK",target.len(),"ETag: \"official\"\r\n");
        let source=target[..prefix].to_vec();
        let original=thread::spawn(move || {
            let (mut s,_)=server.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut r=BufReader::new(&mut s);
            loop {let mut line=String::new(); if r.read_line(&mut line).unwrap()==0 || line=="\r\n" { break; }}
            s.write_all(header.as_bytes()).unwrap();
            s.write_all(&source).unwrap();
            let _=wait.recv_timeout(Duration::from_secs(17));
        });
        let range=format!("Content-Range: bytes {prefix}-{}/{}\r\n",target.len()-1,target.len());
        let (mirror, requests, mirror_thread)=fixture_with_timeout(vec![
            (response("206 Partial Content",target.len()-prefix,&range), target[prefix..].to_vec())
        ], Duration::from_secs(17));
        let temp=Temp::new();
        let route=temp.route(url,Some(Release{size:target.len() as u64,sha256:format!("{:x}",Sha256::digest(&target))}));
        let at=Instant::now();
        let seen=RefCell::new(false);
        let n=tauri::async_runtime::block_on(async {
            let client=Client::builder().no_proxy().build().unwrap();
            run(&route, 10<<20, &|n,_,msg| {
                if n==prefix as u64 && msg.starts_with("已切换") { *seen.borrow_mut()=true; }
            }, &client, Some(&client), &|_,_|std::future::ready(Some((mirror.into(), 4<<20)))).await
        });
        let _=finished.send(());
        original.join().unwrap(); mirror_thread.join().unwrap();
        assert!(at.elapsed() < Duration::from_secs(17), "fallback waited for original to close");
        assert_eq!(n.unwrap(),target.len() as u64);
        assert!(*seen.borrow());
        assert_eq!(fs::read(&route.part).unwrap(),target);
        assert!(requests.lock().unwrap()[0].contains(&format!("range: bytes={prefix}-")));
    }

    #[test]
    fn reconstructs_one_official_asset_across_verified_mirror() {
        let target=(0..131072).map(|i|(i%251) as u8).collect::<Vec<_>>();
        let half=target.len()/2;
        let (url,_,direct_server)=fixture(vec![
            (response("200 OK",target.len(),"ETag: \"origin\"\r\n"),target[..half].to_vec()),
            (response("503 Unavailable",0,""),vec![]),
        ]);
        let extras=format!("Content-Range: bytes {half}-{}/{}\r\nETag: \"mirror\"\r\n",target.len()-1,target.len());
        let (mirror_url,requests,mirror_server)=fixture(vec![
            (response("206 Partial Content",target.len()-half,&extras),target[half..].to_vec())
        ]);
        let temp=Temp::new();
        let route=temp.route(url,Some(Release{size:target.len() as u64,sha256:format!("{:x}",Sha256::digest(&target))}));
        let n=tauri::async_runtime::block_on(async {
            let client=Client::builder().no_proxy().build().unwrap();
            run(&route,2<<20,&|_,_,_|{},&client,Some(&client),
                &|_,_|std::future::ready(Some((mirror_url.into(),2<<20)))).await
        }).unwrap();
        direct_server.join().unwrap(); mirror_server.join().unwrap();
        assert_eq!(n,target.len() as u64);
        assert_eq!(fs::read(&route.part).unwrap(),target);
        assert!(requests.lock().unwrap()[0].contains(&format!("range: bytes={half}-")));
    }
}
