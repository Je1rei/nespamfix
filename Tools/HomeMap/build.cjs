// node Tools/HomeMap/build.cjs country.csv.gz countries.csv
// Sources and attribution in Assets/HomeMap/NOTICE.txt
const fs=require('node:fs'),z=require('node:zlib');
const rows=z.gunzipSync(fs.readFileSync(process.argv[2])).toString().trim().split(/\r?\n/);
const points=new Map(fs.readFileSync(process.argv[3],'utf8').trim().split(/\r?\n/).slice(1).map(s=>s.split(',')).filter(a=>a[1]&&a[2]).map(([code,lat,lon])=>[code,[+lat,+lon]]));
points.set('XK',[42.6,20.9]);points.set('SS',[7,30]);points.set('CW',[12.2,-69]);points.set('SX',[18,-63]);points.set('BQ',[12.2,-68.3]);
const keys=[...points.keys()].sort();
if(keys.length>254)throw Error('country index overflow');
function ip(s){
 if(!s.includes(':'))return Buffer.from(s.split('.').map(Number));
 let [a,b]=s.split('::'),l=a?a.split(':'):[],r=b?b.split(':'):[];
 return Buffer.from([...l,...Array(8-l.length-r.length).fill('0'),...r].map(t=>t.padStart(4,'0')).join(''),'hex');
}
let parts=[],missing=new Set(),counts=[];
for(let width of [4,16]){
 let out=Buffer.alloc(rows.length*(width+1)),off=0,next=Buffer.alloc(width);
 for(let row of rows){
 let [start,end,cc]=row.split(',');
 if(start.includes(':')!==(width===16))continue;
 let a=ip(start),b=ip(end);
 if(!next.equals(a)||Buffer.compare(a,b)>0)throw Error(row+' '+next.toString('hex'));
 next=b;for(let i=width-1;i>=0;i--){if(++next[i]<256)break}
 if(!points.has(cc))missing.add(cc);
 a.copy(out,off);off+=width;out[off++]=keys.indexOf(cc)+1;
 }
 if(next.some(x=>x))throw Error('incomplete');
 counts.push(off/(width+1));parts.push(out.subarray(0,off));
}
const header=Buffer.alloc(9+keys.length*6);header.writeUInt32LE(counts[0]);header.writeUInt32LE(counts[1],4);header[8]=keys.length;
keys.forEach((code,i)=>{let p=9+6*i;header.write(code,p,2,'ascii');points.get(code).forEach((v,j)=>header.writeInt16LE(Math.round(v*100),p+2+2*j))});
const packed=z.gzipSync(Buffer.concat([header,...parts]),{level:6});
fs.writeFileSync('Assets/HomeMap/countries.gz',packed);console.log(counts,missing,packed.length);
