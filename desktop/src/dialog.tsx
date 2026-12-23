import { useEffect, type ReactNode, type RefObject } from 'react'
import { X } from 'lucide-react'
import { IconButton, openDialog } from './ui'

/** A dialog that keeps the page's keys and closes from its own button. */
export function DialogFrame({box,label,title,close,closeText,disabled=false,className,dialogKey,children}:{
  box:RefObject<HTMLDialogElement|null>;label:string;title:ReactNode;close:()=>void;closeText:string
  disabled?:boolean;className?:string;dialogKey?:string;children:ReactNode
}){
  useEffect(()=>box.current?openDialog(box.current):undefined,[box,dialogKey])
  return <dialog key={dialogKey} ref={box} aria-label={label} className={className}
    onCancel={e=>{e.preventDefault();if(!disabled)close()}} onKeyDown={e=>e.stopPropagation()}>
    <div className="modalContent">
      <div className="modalTitle"><h2>{title}</h2>
        <IconButton icon={X} text={closeText} disabled={disabled} run={close}/></div>
      {children}
    </div>
  </dialog>
}
