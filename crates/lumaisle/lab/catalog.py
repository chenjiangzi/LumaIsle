"""Bounded, read-only Lightroom Classic catalog inventory. Never run saved Lua."""
from pathlib import Path, PureWindowsPath
import sqlite3
import re

VALUES = re.compile(r"""(?:^|[{\n,;])\s*([A-Za-z0-9]+)\s*=\s*([-+]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][-+]?\d+)?|true|false|"(?:As Shot|Custom|Daylight|Auto)")(?=\s*[,;}\r\n]|$)""")
TABLES = {"Adobe_images","AgLibraryFolder","AgLibraryRootFolder","AgLibraryFile",
          "AgLibraryKeyword","AgLibraryKeywordImage","AgLibraryCollection","AgLibraryCollectionImage",
          "AgLibraryIPTC","Adobe_imageDevelopSettings"}


def fields(text):
    # Only scalar assignments at the outer settings level. Never treat the
    # values in masks or saved history tables as global controls.
    if not isinstance(text,str) or len(text)>2000000:return {}
    chunk=[];depth=0;quoted=False;escape=False
    for c in text:
        if not quoted and c=='{':depth+=1
        if depth<=1:chunk.append(c)
        if not quoted and c=='}':depth=max(0,depth-1)
        if c=='"' and not escape:quoted=not quoted
        escape=c=='\\' and not escape
    return {k:v.strip('"') for k,v in VALUES.findall(''.join(chunk)) if len(k)<60 and len(v)<64}


def inventory(req):
    path=Path(req["catalog"]).resolve(strict=True)
    if path.suffix.lower()!=".lrcat" or not path.is_file():raise ValueError("请选择 Lightroom Classic 的 .lrcat 文件")
    for suffix in ("-wal","-journal",".lock"):
        f=Path(str(path)+suffix)
        if f.exists() and (suffix==".lock" or f.stat().st_size):
            raise ValueError("检测到正在使用的目录或未合并的日志。请从已关闭的 Lightroom 目录副本导入。")
    newroot=Path(req['root']).resolve(strict=True) if req.get('root') else None
    if newroot and not newroot.is_dir():raise ValueError("重定位根目录不存在")
    connection=sqlite3.connect(path.as_uri()+'?mode=ro&immutable=1',uri=True,timeout=2)
    try:
        c=connection
        c.row_factory=sqlite3.Row
        c.execute("PRAGMA query_only=ON")
        c.execute("PRAGMA trusted_schema=OFF")
        c.setlimit(sqlite3.SQLITE_LIMIT_LENGTH,16000000)
        all_tables={r[0] for r in c.execute("SELECT name FROM sqlite_master WHERE type='table' AND sql NOT LIKE 'CREATE VIRTUAL%'")}
        tables=all_tables & TABLES
        if not {"Adobe_images","AgLibraryFolder","AgLibraryRootFolder","AgLibraryFile"}<=tables:
            raise ValueError("未找到 Lightroom Classic 的图片与目录表")
        def cols(name):
            return {r[1] for r in c.execute(f'PRAGMA table_info("{name}")')}if name in tables else set()
        def rows(table,requested,ids=None,key="id_local"):
            keys=cols(table)
            names=[x for x in requested if x in keys]
            if not names or key not in keys:return []
            columns=','.join('"'+k+'"'for k in names)
            sql=f'SELECT {columns} FROM "{table}"'
            params=[]
            if ids is not None:
                if not ids:return []
                params=list(ids)
                sql+=f' WHERE "{key}" IN ('+','.join('?'for _ in params)+')'
            return [dict(r) for r in c.execute(sql,params)]
        count=c.execute("SELECT COUNT(*) FROM Adobe_images").fetchone()[0]
        limit=min(500,max(1,int(req.get("limit",100))))
        offset=max(0,int(req.get("offset",0)))
        col=cols("Adobe_images")
        if not {"id_local","rootFile"}<=col:raise ValueError("目录缺少照片编号或原片关联字段")
        select=','.join(k for k in ["id_local","rootFile","rating","colorLabels","masterImage","copyName","pick","captureTime"] if k in col)
        imgs=[dict(r) for r in c.execute(f'SELECT {select} FROM Adobe_images ORDER BY id_local LIMIT ? OFFSET ?',(limit,offset))]
        def index(table,keys,ids):
            return {v['id_local']:v for v in rows(table,['id_local',*keys],ids)}
        ids={i['id_local'] for i in imgs}
        files=index('AgLibraryFile',['folder','idx_filename','baseName','extension'],{i['rootFile'] for i in imgs})
        folders=index('AgLibraryFolder',['rootFolder','pathFromRoot'],{f.get('folder') for f in files.values()})
        roots=index('AgLibraryRootFolder',['absolutePath','relativePathFromCatalog'],{f.get('rootFolder')for f in folders.values()})
        def links(table,records,prop):
            rels=rows(table,['image',prop],ids,'image')
            names=index(records,['name'],{s.get(prop) for s in rels})
            out={}
            for rec in rels:
                n=names.get(rec.get(prop),{}).get('name')
                if n and len(out.get(rec['image'],[]))<128:out.setdefault(rec['image'],[]).append(str(n)[:200])
            return out
        collections=links('AgLibraryCollectionImage','AgLibraryCollection','collection')
        keywords=links('AgLibraryKeywordImage','AgLibraryKeyword','tag')
        # Fetch at most the ancestors of this page. A catalog may contain
        # hundreds of thousands of unrelated tags, or even cycles.
        by_image=rows('AgLibraryKeywordImage',['image','tag'],ids,'image')
        needed={link.get('tag') for link in by_image if link.get('tag')}
        tree={}
        for _ in range(24):
            if not needed:break
            incoming={}
            keys=list(needed)
            for j in range(0,len(keys),500):
                incoming.update(index('AgLibraryKeyword',['name','parent'],keys[j:j+500]))
            tree.update(incoming)
            needed={k['parent'] for k in incoming.values() if k.get('parent') and k['parent'] not in tree}
        hierarchy={}
        for link in by_image:
            key=link.get('tag')
            result=hierarchy.setdefault(link['image'],[])
            if len(result)>=128:continue
            parts=[]
            seen=set()
            while key in tree and key not in seen and len(seen)<24:
                seen.add(key)
                name=str(tree[key].get('name') or '').strip()[:160]
                if name:parts.append(name)
                key=tree[key].get('parent')
            if len(parts)>1:
                path_name='|'.join(reversed(parts))
                if path_name not in result:result.append(path_name)
        iptc={x['image']:x for x in rows('AgLibraryIPTC',['image','caption','creator','copyright','title'],ids,'image')}
        develops={}
        if {'image','text'}<=cols('Adobe_imageDevelopSettings') and ids:
            sql="SELECT image,substr(text,1,2000001) FROM Adobe_imageDevelopSettings WHERE image IN ("+','.join('?'for _ in ids)+")"
            for k,t in c.execute(sql,list(ids)):develops[k]=fields(t)
        res=[];missing=0;skipped=0
        for v in imgs:
            i=v['id_local'];f=files.get(v['rootFile'],{});d=folders.get(f.get('folder'),{});root=roots.get(d.get('rootFolder'),{})
            filename=f.get('idx_filename') or (str(f['baseName'])+'.'+str(f['extension']) if f.get('baseName') and f.get('extension') else '')
            rel=str(d.get('pathFromRoot') or '').replace('\\','/')
            pathstr=str(root.get('absolutePath') or '')
            if not root or not filename or PureWindowsPath(filename).name!=filename or PureWindowsPath(rel).anchor or '..' in PureWindowsPath(rel).parts or ':' in filename or '\0' in filename+rel+pathstr:
                skipped+=1;continue
            valid=None
            roots_to_try=[newroot]if newroot else [Path(pathstr)]
            if not newroot and root.get('relativePathFromCatalog'):
                r=Path(root['relativePathFromCatalog'])
                if not r.anchor:roots_to_try.append((path.parent/r).resolve())
            for directory in roots_to_try:
                if not directory.is_absolute() or str(directory).startswith(('\\\\','//')):continue
                probe=directory/rel/filename
                if probe.suffix.lower()[1:] not in ('jpeg','jpg','tif','tiff','png','webp','bmp','psd','psb','rw2','rwl','arw','cr2','cr3','dng','orf','raf','nef','pef','srw','3fr','erf','kdc','mrw','iiq'):continue
                if not probe.is_file():continue
                if newroot and not probe.resolve().is_relative_to(newroot):continue
                valid=str(probe);break
            if not valid:missing+=1;continue
            meta=iptc.get(i,{})
            def string(k):return str(meta.get(k)or'')[:2048]
            res.append(dict(path=valid,rating=max(0,min(5,int(v.get("rating")or 0))),
                            label=str(v.get("colorLabels")or"")[:80],copy=int(i)if v.get('masterImage')and i!=v.get('masterImage')else 0,
                            info=dict(title=string('title')or str(v.get('copyName')or'')[:160],description=string('caption'),creator=string('creator'),
                            copyright=string('copyright'),collection=collections.get(i,[]),keywords=keywords.get(i,[]),
                            hierarchical=hierarchy.get(i,[]),captured=str(v.get('captureTime') or '')[:40],rejected=v.get('pick')==-1),
                            develop=develops.get(i,{})))
        return dict(total=count,offset=offset,page=len(imgs),missing=missing,skipped=skipped,rows=res)
    finally:
        connection.close()
