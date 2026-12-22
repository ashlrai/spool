export function QrCode({rows,label}:{rows:string[];label:string}){
  // One path keeps the squares seamless at any size. Always dark on white:
  // many phone cameras cannot read an inverted code.
  const path=rows.flatMap((row,y)=>[...row].flatMap((bit,x)=>bit==='1'?[`M${x+3} ${y+3}h1v1h-1z`]:[])).join('')
  const size=rows.length+6
  return <svg className="phoneCode" viewBox={`0 0 ${size} ${size}`} role="img" aria-label={label}>
    <rect width={size} height={size} fill="#fff"/><path d={path} fill="#0b0f1c"/></svg>
}
