"""Synthetic tests for worker event shape and separate positive evidence."""
import ast
import io
import json
import os
import time
from contextlib import suppress, contextmanager
from pathlib import Path
import unittest
from codex_execution_proof import codex_execution_proof

def actual_parser(exact_excerpt):
    # Compile ONLY the selected standard-library definitions from the exact
    # public worker.py excerpt. Not main(), no adapter/probe/workload invocation.
    names = {"Refusal", "SignedOut", "Ended", "QuotaPaused", "require", "decode",
             "grok_piece", "counts", "at_the_end", "total", "Steps", "claude_error",
             "common", "looks_like_json", "messages_reply", "speaks_in_events",
             "stream_reply"}
    constants = {"LIMIT", "WINDOWS", "COUNTS", "WITHIN"}
    tree = ast.parse(exact_excerpt, filename="exact-worker-excerpt.py")
    keep = []
    for n in tree.body:
        if isinstance(n, (ast.FunctionDef, ast.ClassDef)) and n.name in names:
            keep.append(n)
        elif isinstance(n, ast.Assign) and len(n.targets) == 1 and isinstance(n.targets[0], ast.Name) and n.targets[0].id in constants:
            keep.append(n)
    assert {n.name for n in keep if isinstance(n, (ast.FunctionDef, ast.ClassDef))} == names
    scope = {"json":json,"time":time,"os":os,"suppress":suppress,"contextmanager":contextmanager}
    exec(compile(ast.Module(body=keep,type_ignores=[]), "exact-worker-excerpt.py", "exec"),scope)
    return scope["stream_reply"]

def tests(classifier, actual):
    thread={"type":"thread.started","thread_id":"synthetic-thread"}
    start={"type":"turn.started"}
    msg={"type":"item.completed","item":{"id":"item_1","type":"agent_message","text":"synthetic response"}}
    done={"type":"turn.completed","usage":{"input_tokens":123,"cached_input_tokens":0,"output_tokens":7,"reasoning_output_tokens":0}}
    def wire(*rows):
        return ("\n".join(json.dumps(r,separators=(",",":")) for r in rows)+"\n").encode()
    def accepted(*rows,provider="codex",bound=True,code=0):
        return classifier(provider,bound,code,wire(*rows)) == "codex_completed_turn_positive_usage"
    passed=[]
    def check(name,test):
        assert test,name
        passed.append(name)
    good=wire(thread,start,msg,done)
    actual_answer,actual_tokens=actual("codex",io.BytesIO(good))
    check("exact current actual parser consumes official positive event shape", actual_answer==msg["item"]["text"] and actual_tokens==130)
    check("same exact stream yields fixed positive proof", accepted(thread,start,msg,done))
    check("valid no final LF", classifier("codex",True,0,good[:-1])=="codex_completed_turn_positive_usage")
    check("bounded reasoning and command events before actual message allowed",accepted(thread,start,
      {"type":"item.completed","item":{"type":"reasoning","id":"item_r","text":"synthetic"}},
      {"type":"item.started","item":{"type":"command_execution","id":"item_cmd","status":"in_progress"}},
      {"type":"item.completed","item":{"type":"command_execution","id":"item_cmd","status":"completed"}},
      msg,done))
    check("completed-only agent item remains valid",accepted(thread,start,msg,done))
    check("unrelated started item need not finish for positive message/turn",accepted(thread,start,
      {"type":"item.started","item":{"id":"item_pending","type":"command_execution","status":"in_progress"}},msg,done))
    check("same item id stable across started updated completed",accepted(thread,start,
      {"type":"item.started","item":{"id":"item_1","type":"agent_message"}},
      {"type":"item.updated","item":{"id":"item_1","type":"agent_message"}},msg,done))
    check("started command id cannot become completed agent message",not accepted(thread,start,
      {"type":"item.started","item":{"id":"item_1","type":"command_execution"}},msg,done))
    check("updated different item type rejected",not accepted(thread,start,
      {"type":"item.started","item":{"id":"item_1","type":"agent_message"}},
      {"type":"item.updated","item":{"id":"item_1","type":"reasoning"}},msg,done))
    check("updated-only stable type then completed valid",accepted(thread,start,
      {"type":"item.updated","item":{"id":"item_1","type":"agent_message"}},msg,done))
    check("updated-only command id cannot become completed agent message",not accepted(thread,start,
      {"type":"item.updated","item":{"id":"item_1","type":"command_execution"}},msg,done))
    check("completed id cannot later update",not accepted(thread,start,msg,
      {"type":"item.updated","item":{"id":"item_1","type":"agent_message"}},done))
    check("wrong provider unknown",not accepted(thread,start,msg,done,provider="claude"))
    check("untrusted subprocess provenance unknown",not accepted(thread,start,msg,done,bound=False))
    check("non-boolean bound unknown",not accepted(thread,start,msg,done,bound=1))
    check("nonzero exit unknown",not accepted(thread,start,msg,done,code=1))
    check("boolean exit rejected",not accepted(thread,start,msg,done,code=False))
    check("thread only unknown",not accepted(thread))
    check("turn start only unknown",not accepted(thread,start))
    check("positive usage without actual agent message unknown",not accepted(thread,start,done))
    check("message without completed turn unknown",not accepted(thread,start,msg))
    check("empty agent output unknown",not accepted(thread,start,{**msg,"item":{**msg["item"],"text":" "}},done))
    check("malformed agent item unknown",not accepted(thread,start,{**msg,"item":{**msg["item"],"text":None}},done))
    check("failed agent item unknown",not accepted(thread,start,{**msg,"item":{**msg["item"],"status":"failed"}},done))
    check("unknown item kind unknown",not accepted(thread,start,{**msg,"item":{**msg["item"],"type":"future_kind"}},done))
    check("synthetic foreign normalized event cannot stand for Codex item",not accepted(thread,start,{"type":"assistant","message":{"content":[{"type":"text","text":"synthetic"}]}},done))
    check("missing thread id unknown",not accepted({"type":"thread.started"},start,msg,done))
    check("invalid thread id unknown",not accepted({**thread,"thread_id":" "},start,msg,done))
    check("missing turn start unknown",not accepted(thread,msg,done))
    check("duplicate turn start unknown",not accepted(thread,start,start,msg,done))
    check("duplicate completed item id unknown",not accepted(thread,start,msg,msg,done))
    check("unknown event unreadable",not accepted(thread,start,{"type":"new_event"},msg,done))
    check("auth failure unknown",not accepted(thread,start,{"type":"turn.failed","error":{"kind":"authRequired"}}))
    check("error followed by synthetic success unknown",not accepted(thread,start,{"type":"error","message":"synthetic"},msg,done))
    check("contradictory completion with error unknown",not accepted(thread,start,msg,{**done,"error":{}}))
    check("late event after terminal unknown",not accepted(thread,start,msg,done,{"type":"thread.started","thread_id":"other"}))
    check("zero input unknown",not accepted(thread,start,msg,{**done,"usage":{"input_tokens":0,"output_tokens":7}}))
    check("zero output unknown",not accepted(thread,start,msg,{**done,"usage":{"input_tokens":123,"output_tokens":0}}))
    check("missing usage unknown",not accepted(thread,start,msg,{"type":"turn.completed"}))
    check("missing output usage unknown",not accepted(thread,start,msg,{**done,"usage":{"input_tokens":123}}))
    check("boolean usage unknown",not accepted(thread,start,msg,{**done,"usage":{"input_tokens":True,"output_tokens":7}}))
    check("float usage unknown",not accepted(thread,start,msg,{**done,"usage":{"input_tokens":1.5,"output_tokens":7}}))
    check("huge usage unknown",not accepted(thread,start,msg,{**done,"usage":{"input_tokens":10**30,"output_tokens":7}}))
    check("negative usage unknown",not accepted(thread,start,msg,{**done,"usage":{"input_tokens":-1,"output_tokens":7}}))
    check("optional usage absent valid",accepted(thread,start,msg,{**done,"usage":{"input_tokens":123,"output_tokens":7}}))
    check("nonnegative optional usage valid",accepted(thread,start,msg,{**done,"usage":{"input_tokens":123,"output_tokens":7,"cached_input_tokens":0,"reasoning_output_tokens":3}}))
    check("negative cached usage rejected",not accepted(thread,start,msg,{**done,"usage":{**done["usage"],"cached_input_tokens":-4}}))
    check("string reasoning usage rejected",not accepted(thread,start,msg,{**done,"usage":{**done["usage"],"reasoning_output_tokens":"bad"}}))
    check("independent malformed optional usage rejected",not accepted(thread,start,msg,{**done,"usage":{**done["usage"],"cached_input_tokens":-4,"reasoning_output_tokens":"bad"}}))
    check("boolean optional usage rejected",not accepted(thread,start,msg,{**done,"usage":{**done["usage"],"cached_input_tokens":False}}))
    check("fractional optional usage rejected",not accepted(thread,start,msg,{**done,"usage":{**done["usage"],"reasoning_output_tokens":0.5}}))
    check("oversized optional usage rejected",not accepted(thread,start,msg,{**done,"usage":{**done["usage"],"cached_input_tokens":10**30}}))
    check("explicit null optional usage rejected",not accepted(thread,start,msg,{**done,"usage":{**done["usage"],"reasoning_output_tokens":None}}))
    check("official version-optional cache_write_input_tokens absent valid",accepted(thread,start,msg,{**done,"usage":{**done["usage"]}}))
    check("official cache_write_input_tokens zero valid",accepted(thread,start,msg,{**done,"usage":{**done["usage"],"cache_write_input_tokens":0}}))
    check("official cache_write_input_tokens positive valid",accepted(thread,start,msg,{**done,"usage":{**done["usage"],"cache_write_input_tokens":13}}))
    check("official cache_write_input_tokens negative rejected",not accepted(thread,start,msg,{**done,"usage":{**done["usage"],"cache_write_input_tokens":-1}}))
    check("official cache_write_input_tokens string rejected",not accepted(thread,start,msg,{**done,"usage":{**done["usage"],"cache_write_input_tokens":"1"}}))
    check("official cache_write_input_tokens boolean rejected",not accepted(thread,start,msg,{**done,"usage":{**done["usage"],"cache_write_input_tokens":False}}))
    check("official cache_write_input_tokens float rejected",not accepted(thread,start,msg,{**done,"usage":{**done["usage"],"cache_write_input_tokens":1.5}}))
    check("official cache_write_input_tokens oversized rejected",not accepted(thread,start,msg,{**done,"usage":{**done["usage"],"cache_write_input_tokens":10**30}}))
    check("official cache_write_input_tokens null rejected",not accepted(thread,start,msg,{**done,"usage":{**done["usage"],"cache_write_input_tokens":None}}))
    check("duplicate JSON field unknown",classifier("codex",True,0,good.replace(b'"input_tokens":123',b'"input_tokens":123,"input_tokens":123')) is None)
    check("non-finite JSON unknown",classifier("codex",True,0,good.replace(b'"input_tokens":123',b'"input_tokens":NaN')) is None)
    check("invalid UTF8 unknown",classifier("codex",True,0,good.replace(b'synthetic response',b'\xff')) is None)
    check("JSON syntax invalid unknown",classifier("codex",True,0,good[:-5]) is None)
    check("extra blank line unknown",classifier("codex",True,0,good+b"\n") is None)
    check("oversized stream unknown",classifier("codex",True,0,b"x"*(2*1024*1024+1)) is None)
    check("oversized single line unknown",not accepted(thread,start,{**msg,"item":{**msg["item"],"text":"x"*(128*1024)}},done))
    check("too many events unknown",classifier("codex",True,0,b"{}\n"*4097) is None)
    check("only fixed marker returned no raw text id or usage",classifier("codex",True,0,good)=="codex_completed_turn_positive_usage")
    # Existing parser need not enforce usage; behavior unchanged, stricter
    # telemetry proof is separate and doesn't redefine valid replies.
    no_usage=wire(thread,start,msg,{"type":"turn.completed"})
    a2,_=actual("codex",io.BytesIO(no_usage))
    check("actual reply parser may accept no usage, proof correctly unavailable",a2==msg["item"]["text"] and classifier("codex",True,0,no_usage) is None)
    empty=wire(thread,start,{**msg,"item":{**msg["item"],"text":""}},done)
    a3,_=actual("codex",io.BytesIO(empty))
    check("actual reply parser may accept empty string, positive proof unavailable",a3=="" and classifier("codex",True,0,empty) is None)
    return passed


class CodexExecutionProofTests(unittest.TestCase):
    def test_synthetic_event_contract_and_existing_reply_parser(self):
        # Read public source only. actual_parser selects the existing pure
        # definitions by AST; it does not import or invoke the worker entrypoint.
        source = Path(__file__).with_name("worker.py").read_text(encoding="utf-8")
        passed = tests(codex_execution_proof, actual_parser(source))
        self.assertEqual(len(passed), 73)


if __name__ == "__main__":
    unittest.main()
