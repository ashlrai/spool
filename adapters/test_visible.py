"""Offline synthetic readings only. Never invoke osascript or a browser."""

from contextlib import redirect_stderr, redirect_stdout
import io
import json
import shutil
import subprocess
import threading
import unittest
from unittest.mock import patch

import visible

URL = "https://platform.openai.com/settings/organization/billing/overview"
LABEL = "Promotional credits remaining"
NOW = 1_798_700_000
RESET = NOW + 1000
AMOUNT = ["--limit-cents", "50000"]
PRIVATE = "PRIVATE_BROWSER_DATA"
NO_OBSERVATION = ("No visible amount matched the case-sensitive label exactly once. "
                  "Open the exact page given by --url in the front tab, keep the browser "
                  "window frontmost with that tab focused, check the exact label given by "
                  "--label, and retry.\n")
INVALID_OPTIONS = ("The options are invalid, so the browser was not read. Run this program "
                   "with --help, correct them, and retry.\n")
EXPIRED_RESET = ("The reset time has passed. Set --reset-at to a future Unix "
                 "timestamp and retry.\n")
READ_FAILED = ("The browser read failed. Open the --url page in the front tab, allow "
               "Automation and JavaScript from Apple Events, and retry.\n")
TIMED_OUT = ("The browser did not answer in time. Check for a macOS permission "
             "prompt or a hung browser and retry.\n")


@unittest.skipUnless(shutil.which("node"), "Node runs the isolated DOM fixture")
class FocusedTables(unittest.TestCase):
    def node(self, harness, body):
        run = subprocess.run([shutil.which("node"), "-"], input=harness.replace("BODY", body).encode(),
                             capture_output=True, timeout=5)
        self.assertEqual(run.returncode, 0, run.stderr)

    def test_shared_ancestors_are_styled_once(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture() {
    let styles = 0, next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const element = (parentElement, opacity) => ({parentElement, opacity, closest:()=>null});
    let root = element(null, "1");
    for (let i = 0; i < 20; i++) root = element(root, "1");
    const faded = element(root, "0"), nodes = [];
    for (let i = 0; i < 30; i++) {
        const data = "Grant " + i + ": $" + i;
        nodes.push({data, length:data.length,
            parentElement:element(i === 1 || i === 2 ? faded : root, "1")});
    }
    const rect = {left:0, top:0, right:10, bottom:10, width:10, height:10};
    const getComputedStyle = el => {
        styles++;
        return {visibility:"visible", opacity:el.opacity, color:"black"};
    };
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null, getClientRects:()=>[rect]}),
        elementFromPoint:()=>current.parentElement};
    const result = BODY;
    return {styles, names:JSON.parse(result).map(row => row[0])};
}
const {styles, names} = capture();
if (names.length !== 28 || names.includes("Grant 1") || names.includes("Grant 2")) process.exit(1);
// 21 shared ancestors, 28 visible parents, and two checks in the faded branch.
if (styles !== 51) process.exit(2);
"""
        self.node(harness, body)

    def test_text_in_one_faded_branch_is_styled_once(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture() {
    let styles = 0, next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, opacity:"1", closest:()=>null};
    const faded = {parentElement:root, opacity:"0", closest:()=>null};
    const rect = {left:0, top:0, right:10, bottom:10, width:10, height:10};
    const nodes = [];
    for (let i = 0; i < 20; i++) {
        const data = "Grant " + i + ": $" + i;
        nodes.push({data, length:data.length, parentElement:faded});
    }
    const getComputedStyle = el => {
        styles++;
        return {visibility:"visible", opacity:el.opacity, color:"black"};
    };
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null, getClientRects:()=>[rect]}),
        elementFromPoint:()=>current.parentElement};
    const result = BODY;
    return {styles, result};
}
const {styles, result} = capture();
if (result !== "[]") process.exit(1);
if (styles !== 1) process.exit(2);
"""
        self.node(harness, body)

    def test_text_under_a_faded_element_is_not_styled(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture() {
    let styles = 0, next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, opacity:"1", closest:()=>null};
    const faded = {parentElement:root, opacity:"0", closest:()=>null};
    const rect = {left:0, top:0, right:10, bottom:10, width:10, height:10};
    const nodes = [];
    for (let i = 0; i < 20; i++) {
        const data = "Grant " + i + ": $" + i;
        nodes.push({data, length:data.length,
            parentElement:{parentElement:faded, opacity:"1", closest:()=>null}});
    }
    const getComputedStyle = el => {
        styles++;
        return {visibility:"visible", opacity:el.opacity, color:"black"};
    };
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null, getClientRects:()=>[rect]}),
        elementFromPoint:()=>current.parentElement};
    const result = BODY;
    return {styles, result};
}
const {styles, result} = capture();
if (result !== "[]") process.exit(1);
// The faded element and the first parent are styled; the other 19 parents are not.
if (styles !== 2) process.exit(2);
"""
        self.node(harness, body)

    def test_faded_branch_skips_hit_testing(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture() {
    let hits = 0, next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, opacity:"1", closest:()=>null};
    const faded = {parentElement:root, opacity:"0", closest:()=>null};
    const rect = {left:0, top:0, right:10, bottom:10, width:10, height:10};
    const nodes = [{data:"Grant 0: $0", length:11, parentElement:root}];
    for (let i = 1; i <= 20; i++) {
        const data = "Grant " + i + ": $" + i;
        nodes.push({data, length:data.length, parentElement:faded});
    }
    const getComputedStyle = el => ({visibility:"visible", opacity:el.opacity, color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null, getClientRects:()=>[rect]}),
        elementFromPoint:()=>{ hits++; return current.parentElement; }};
    const result = BODY;
    return {hits, result};
}
const {hits, result} = capture();
if (result !== '[["Grant 0","$0"]]') process.exit(1);
if (hits !== 1) process.exit(2);
"""
        self.node(harness, body)

    def test_inert_text_is_ignored_during_visible_reads(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture(inert) {
    let next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    const parent = {parentElement:root, closest:s => inert && s.includes("[inert]") ? {} : null};
    const nodes = [{data:"Promotional credits: $5", length:23, parentElement:parent}];
    const rect = {left:0, top:0, right:90, bottom:16, width:90, height:16};
    const getComputedStyle = () => ({visibility:"visible", opacity:"1", color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null, getClientRects:()=>[rect]}),
        elementFromPoint:()=>current.parentElement};
    const result = BODY;
    return result;
}
if (capture(false) !== '[["Promotional credits","$5"]]') process.exit(1);
if (capture(true) !== "[]") process.exit(2);
"""
        self.node(harness, body)

    def test_text_with_a_transparent_fill_is_not_read(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture(fill) {
    let next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    const nodes = [{data:"Promotional credits: $5", length:23, parentElement:root}];
    const rect = {left:0, top:0, right:90, bottom:16, width:90, height:16};
    const getComputedStyle = () => Object.assign(
        {visibility:"visible", opacity:"1", color:"black"}, fill);
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null, getClientRects:()=>[rect]}),
        elementFromPoint:()=>current.parentElement};
    const result = BODY;
    return result;
}
const read = '[["Promotional credits","$5"]]';
if (capture({}) !== read || capture({webkitTextFillColor:"red"}) !== read) process.exit(1);
// Fully transparent text keeps its box and still passes hit testing.
if (capture({color:"rgba(255, 255, 255, 0)"}) !== "[]") process.exit(2);
if (capture({webkitTextFillColor:"rgba(0, 0, 0, 0)"}) !== "[]") process.exit(3);
if (capture({color:"rgb(0, 0, 0)"}) !== read || capture({webkitTextFillColor:"rgb(255, 0, 0)"}) !== read) process.exit(4);
if (capture({color:"rgba(0, 0, 0, 0)", webkitTextFillColor:"rgb(255, 0, 0)"}) !== read) process.exit(5);
if (capture({color:"color(display-p3 1 0 0 / 0)"}) !== "[]") process.exit(6);
if (capture({color:"rgba(0, 0, 0, 0%)"}) !== "[]") process.exit(10);
if (capture({color:"color(display-p3 1 0 0 / 0%)"}) !== "[]") process.exit(11);
if (capture({color:"transparent"}) !== "[]") process.exit(12);
if (capture({webkitTextFillColor:"transparent"}) !== "[]") process.exit(13);
if (capture({color:"color(display-p3 1 0 0 / 0.5)"}) !== read) process.exit(7);
for (const webkitTextSecurity of ["circle", "disc", "square"])
    if (capture({webkitTextSecurity}) !== "[]") process.exit(8);
if (capture({webkitTextSecurity:"none"}) !== read) process.exit(9);
"""
        self.node(harness, body)

    def test_opaque_child_under_transparent_ancestor_is_read(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture(order, filter = "none") {
    let next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, color:"rgba(0, 0, 0, 0)", closest:()=>null};
    const child = {parentElement:root, color:"black", closest:()=>null};
    const items = [
        {data:"Hidden credits: $9", length:18, parentElement:root},
        {data:"Promotional credits: $5", length:23, parentElement:child},
    ];
    const nodes = order ? items : items.slice().reverse();
    const rect = {left:0, top:0, right:90, bottom:16, width:90, height:16};
    const getComputedStyle = el => ({visibility:"visible", opacity:"1", color:el.color,
        filter:el === root ? filter : "none"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null, getClientRects:()=>[rect]}),
        elementFromPoint:()=>current.parentElement};
    const result = BODY;
    return result;
}
const read = '[["Promotional credits","$5"]]';
if (capture(true) !== read) process.exit(1);
if (capture(false) !== read) process.exit(2);
if (capture(false, "opacity(0)") !== "[]") process.exit(3);
if (capture(true, "opacity(0.5)") !== read) process.exit(4);
if (capture(false, "opacity(0.0)") !== "[]") process.exit(5);
if (capture(false, "opacity(0.00%)") !== "[]") process.exit(6);
"""
        self.node(harness, body)

    def test_page_without_a_body_yet_is_no_observation(self):
        # A real TreeWalker rejects a null root, and that failed the whole read.
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture(loaded) {
    let next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    const nodes = [{data:"Promotional credits: $5", length:23, parentElement:root}];
    const rect = {left:0, top:0, right:90, bottom:16, width:90, height:16};
    const getComputedStyle = () => ({visibility:"visible", opacity:"1", color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:loaded ? root : null,
        createTreeWalker:node => {
            if (!node) throw new TypeError("parameter 1 is not of type 'Node'.");
            return {nextNode:()=>current = nodes[next++]};
        },
        createRange:()=>({selectNodeContents:()=>null, getClientRects:()=>[rect]}),
        elementFromPoint:()=>current.parentElement};
    const result = BODY;
    return result;
}
// The address matches but the body has not arrived: no evidence either way.
if (capture(false) !== "") process.exit(1);
const rows = JSON.parse(capture(true));
if (rows.length !== 1 || rows[0][0] !== "Promotional credits" || rows[0][1] !== "$5") process.exit(2);
"""
        self.node(harness, body)

    def test_visible_child_in_a_hidden_branch_is_read(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture(visibility) {
    let next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, visibility:"hidden", closest:()=>null};
    const child = {parentElement:root, visibility, closest:()=>null};
    const nodes = [
        {data:"Promotional credits: $5", length:23, parentElement:child},
        {data:"Hidden credits: $9", length:18, parentElement:root},
    ];
    const rect = {left:0, top:0, right:90, bottom:16, width:90, height:16};
    const getComputedStyle = el => ({visibility:el.visibility, opacity:"1", color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null, getClientRects:()=>[rect]}),
        elementFromPoint:()=>current.parentElement};
    const result = BODY;
    return result;
}
const read = '[["Promotional credits","$5"]]';
if (capture("visible") !== read) process.exit(1);
if (capture("hidden") !== "[]") process.exit(2);
"""
        self.node(harness, body)

    def test_hidden_text_is_not_traced_to_the_root(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture(hiddenStyle) {
    let styles = 0, next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const element = (parentElement, style) => ({parentElement, style, closest:()=>null});
    let root = element(null, {});
    for (let i = 0; i < 20; i++) root = element(root, {});
    const rect = {left:0, top:0, right:10, bottom:10, width:10, height:10};
    const nodes = [];
    for (let i = 0; i < 20; i++) {
        const data = "Grant " + i + ": $" + i;
        nodes.push({data, length:data.length, parentElement:element(root, hiddenStyle)});
    }
    const getComputedStyle = el => {
        styles++;
        return Object.assign({visibility:"visible", opacity:"1", color:"black"}, el.style);
    };
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null, getClientRects:()=>[rect]}),
        elementFromPoint:()=>current.parentElement};
    const result = BODY;
    return {styles, result};
}
for (const hiddenStyle of [{visibility:"hidden"}, {color:"rgba(0, 0, 0, 0)"}]) {
    const {styles, result} = capture(hiddenStyle);
    if (result !== "[]") process.exit(1);
    if (styles !== 20) process.exit(2);
}
"""
        self.node(harness, body)

    def test_irrelevant_text_is_not_hit_tested(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture() {
    let hits = 0, next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    const rect = {left:0, top:0, right:90, bottom:16, width:90, height:16};
    const nodes = [];
    for (let i = 0; i < 20; i++) {
        const data = "Reset soon! " + i;
        nodes.push({data, length:data.length, parentElement:root});
    }
    for (const data of ["Promotional credits", "$5"])
        nodes.push({data, length:data.length, parentElement:root});
    const getComputedStyle = () => ({visibility:"visible", opacity:"1", color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null, getClientRects:()=>[rect]}),
        elementFromPoint:()=>{ hits++; return current.parentElement; }};
    const result = BODY;
    return {hits, result};
}
const {hits, result} = capture();
if (result !== '[["Promotional credits","$5"]]') process.exit(1);
if (hits !== 2) process.exit(2);
"""
        self.node(harness, body)

    def test_unpaired_labels_are_not_hit_tested(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture() {
    let hits = 0, next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    const nodes = [];
    for (let i = 0; i < 20; i++) {
        const data = "Reset group " + i, top = i * 4;
        nodes.push({data, length:data.length, parentElement:root,
            rects:[{left:0, top, right:90, bottom:top + 4, width:90, height:4}]});
    }
    for (const [data, top] of [["Promotional credits", 80], ["$5", 84]])
        nodes.push({data, length:data.length, parentElement:root,
            rects:[{left:0, top, right:90, bottom:top + 4, width:90, height:4}]});
    const getComputedStyle = () => ({visibility:"visible", opacity:"1", color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null, getClientRects:()=>current.rects}),
        elementFromPoint:()=>{ hits++; return root; }};
    const result = BODY;
    return {hits, result};
}
const {hits, result} = capture();
if (result !== '[[\"Promotional credits\",\"$5\"]]') process.exit(1);
if (hits !== 2) process.exit(2);
"""
        self.node(harness, body)

    def test_irrelevant_text_is_not_measured(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture(texts) {
    let reads = 0, next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    const rect = {left:0, top:0, right:90, bottom:16, width:90, height:16};
    const nodes = texts.map(data => ({data, length:data.length, parentElement:root}));
    const getComputedStyle = () => ({visibility:"visible", opacity:"1", color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null,
            getClientRects:()=>{ reads++; return [rect]; }}),
        elementFromPoint:()=>current.parentElement};
    const result = BODY;
    return {reads, result};
}
const other = Array(20).fill("Reset soon!");
const plain = capture([...other, "Promotional credits", "$5"]);
if (plain.result !== '[["Promotional credits","$5"]]') process.exit(1);
if (plain.reads !== 2) process.exit(2);
// The first other line after a label still separates it from the amount.
const split = capture(["Promotional credits", ...other, "$5"]);
if (split.result !== "[]") process.exit(3);
if (split.reads !== 2) process.exit(4);
"""
        self.node(harness, body)

    def test_unusable_amounts_are_not_measured(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture(texts) {
    let reads = 0, next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    const rect = {left:0, top:0, right:90, bottom:16, width:90, height:16};
    const nodes = texts.map(data => ({data, length:data.length, parentElement:root}));
    const getComputedStyle = () => ({visibility:"visible", opacity:"1", color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null,
            getClientRects:()=>{ reads++; return [rect]; }}),
        elementFromPoint:()=>current.parentElement};
    const result = BODY;
    return {reads, result};
}
const standalone = Array.from({length:20}, (_, i) => "$" + (i + 1));
const plain = capture([...standalone, "Total! $99", "Promotional credits", "$5"]);
if (plain.result !== '[["Promotional credits","$5"]]') process.exit(1);
if (plain.reads !== 2) process.exit(2);
// An unusable amount after a label still separates it from a later amount.
const split = capture(["Promotional credits", "Total! $99", "$5"]);
if (split.result !== "[]") process.exit(3);
if (split.reads !== 2) process.exit(4);
"""
        self.node(harness, body)

    def test_excluded_container_text_is_not_measured(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture(items, selector = "button", opacity = "1") {
    let reads = 0, next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    const excluded = {parentElement:root, closest:s => s.split(",").includes(selector) ? {} : null};
    const rect = {left:0, top:0, right:90, bottom:16, width:90, height:16};
    let textReads = 0;
    const nodes = items.map(([data, skip]) => ({
        get data() { textReads++; return data; },
        length:data.length, parentElement:skip ? excluded : root
    }));
    const getComputedStyle = el => ({visibility:"visible", opacity:el === excluded ? opacity : "1", color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null,
            getClientRects:()=>{ reads++; return [rect]; }}),
        elementFromPoint:()=>current.parentElement};
    const result = BODY;
    return {reads, textReads, result};
}
const buttons = Array.from({length:20}, (_, i) => ["Button " + i, true]);
const inline = capture([...buttons, ["Credits: $5", false]]);
if (inline.result !== '[["Credits","$5"]]' || inline.textReads !== 2) process.exit(10);
const plain = capture([...buttons, ["Promotional credits", false], ["$5", false]]);
if (plain.result !== '[["Promotional credits","$5"]]') process.exit(1);
if (plain.reads !== 2) process.exit(2);
// Visible text in an excluded container after a label still separates it from a later amount.
const split = capture([["Promotional credits", false], ["Button 0", true], ["$5", false]]);
if (split.result !== "[]") process.exit(3);
if (split.reads !== 2) process.exit(4);
const usage = [["Usage: 0% used", true]];
const busy = capture(usage, '[aria-busy="true"]');
if (busy.result !== "[]" || busy.reads !== 0) process.exit(5);
if (capture(usage, '[aria-busy="false"]').result !== '[["Usage","0% used"]]') process.exit(6);
const offer = capture([["Credits: $50", true]], '[role="button"]');
if (offer.result !== "[]" || offer.reads !== 0) process.exit(7);
const faded = capture(buttons, null, "0");
if (faded.result !== "[]" || faded.reads !== 1) process.exit(8);
// A known hidden parent can still separate a label from an amount.
const blocked = capture([buttons[0], ["Promotional credits", false], buttons[1], ["$5", false]], null, "0");
if (blocked.result !== "[]" || blocked.reads !== 3) process.exit(9);
"""
        self.node(harness, body)

    def test_surrounding_whitespace_does_not_count_toward_the_line_limit(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture() {
    let next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    const data = " ".repeat(80) + "Promotional credits: $5" + " ".repeat(80);
    const nodes = [{data, length:data.length, parentElement:root}];
    const rect = {left:0, top:0, right:90, bottom:16, width:90, height:16};
    const getComputedStyle = () => ({visibility:"visible", opacity:"1", color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null, getClientRects:()=>[rect]}),
        elementFromPoint:()=>current.parentElement};
    const result = BODY;
    return result;
}
if (capture() !== '[["Promotional credits","$5"]]') process.exit(1);
"""
        self.node(harness, body)

    def test_label_text_is_stripped_once_for_each_text_node(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture(suffix) {
    let replacements = 0, next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    const rect = {left:0, top:0, right:90, bottom:16, width:90, height:16};
    const nodes = [];
    for (let i = 0; i < 20; i++) {
        const data = "Grant " + i + suffix;
        nodes.push({data, length:data.length, parentElement:root});
    }
    const getComputedStyle = () => ({visibility:"visible", opacity:"1", color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null, getClientRects:()=>[rect]}),
        elementFromPoint:()=>current.parentElement};
    const original = String.prototype.replace;
    String.prototype.replace = function(search, replacement) {
        replacements++;
        return original.call(this, search, replacement);
    };
    const result = BODY;
    String.prototype.replace = original;
    return {replacements, result};
}
const stripped = capture(":");
if (stripped.result !== "[]" || stripped.replacements !== 20) process.exit(1);
const plain = capture("");
if (plain.result !== "[]") process.exit(2);
if (plain.replacements !== 0) process.exit(3);
"""
        self.node(harness, body)

    def test_capture_reuses_one_range_across_text_nodes(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture() {
    let ranges = 0, next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    const rect = {left:0, top:0, right:10, bottom:10, width:10, height:10};
    const nodes = [];
    for (let i = 0; i < 20; i++) {
        const data = "Grant " + i + ": $" + i;
        nodes.push({data, length:data.length, parentElement:root});
    }
    const getComputedStyle = () => ({visibility:"visible", opacity:"1", color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>{
            ranges++;
            return {selectNodeContents:()=>null, getClientRects:()=>[rect]};
        },
        elementFromPoint:()=>current.parentElement};
    const result = BODY;
    return {ranges, count:JSON.parse(result).length};
}
const {ranges, count} = capture();
if (count !== 20) process.exit(1);
if (ranges !== 1) process.exit(2);
"""
        self.node(harness, body)

    def test_repeated_parent_elements_check_closest_once(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture() {
    let lookups = 0, next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>{ lookups++; return null; }};
    const excluded = {parentElement:root, closest:()=>{ lookups++; return {}; }};
    const rect = {left:0, top:0, right:10, bottom:10, width:10, height:10};
    const nodes = [];
    for (let i = 0; i < 20; i++) {
        const data = "Grant " + i + ": $" + i;
        nodes.push({data, length:data.length, parentElement:root});
        const hidden = "Hidden " + i + ": $" + i;
        nodes.push({data:hidden, length:hidden.length, parentElement:excluded});
    }
    const getComputedStyle = () => ({visibility:"visible", opacity:"1", color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null, getClientRects:()=>[rect]}),
        elementFromPoint:()=>current.parentElement};
    const result = BODY;
    return {lookups, count:JSON.parse(result).length};
}
const {lookups, count} = capture();
if (count !== 20) process.exit(1);
if (lookups !== 2) process.exit(2);
"""
        self.node(harness, body)

    def test_dashboard_shared_ancestors_are_styled_once(self):
        body = visible._DASHBOARD.replace("EXPECTED_URL", '"page"').replace(
            "COLLECT_ROWS", "for (const cell of cells) if (visible(cell)) rows.push([text(cell)]);")
        harness = r"""
function capture() {
    let styles = 0;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100;
    const rect = {left:0, top:0, right:10, bottom:10};
    const element = (parentElement, opacity, innerText) => ({parentElement, opacity, innerText,
        closest:()=>null, getBoundingClientRect:()=>rect, contains:()=>true});
    let root = element(null, "1");
    for (let i = 0; i < 20; i++) root = element(root, "1");
    const faded = element(root, "0"), cells = [];
    for (let i = 0; i < 30; i++)
        cells.push(element(i === 1 || i === 2 ? faded : root, "1", "Grant " + i));
    const getComputedStyle = el => {
        styles++;
        return {visibility:"visible", display:"block", opacity:el.opacity};
    };
    const document = {visibilityState:"visible", hasFocus:()=>true, elementFromPoint:()=>root};
    const result = BODY;
    return {styles, names:JSON.parse(result).rows.map(row => row[0])};
}
const {styles, names} = capture();
if (names.length !== 28 || names.includes("Grant 1") || names.includes("Grant 2")) process.exit(1);
// 21 shared ancestors, 28 visible cells, and two checks in the faded branch.
if (styles !== 51) process.exit(2);
"""
        self.node(harness, body)

    def test_transparent_dashboard_text_is_not_read(self):
        body = visible._DASHBOARD.replace("EXPECTED_URL", '"page"').replace(
            "COLLECT_ROWS", "for (const cell of cells) if (visible(cell)) rows.push([text(cell)]);")
        harness = r"""
function capture(fill) {
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100;
    const rect = {left:0, top:0, right:90, bottom:16};
    const cell = {parentElement:null, opacity:"1", innerText:"Grant",
        closest:()=>null, getBoundingClientRect:()=>rect, contains:()=>true};
    const getComputedStyle = el => Object.assign(
        {visibility:"visible", display:"block", opacity:el.opacity, color:"black"}, fill);
    const cells = [cell];
    const document = {visibilityState:"visible", hasFocus:()=>true,
        elementFromPoint:()=>cell};
    const result = BODY;
    return result;
}
const row = '{"rows":[["Grant"]],"accounts":[]}';
if (capture({}) !== row) process.exit(1);
if (capture({color:"rgba(0, 0, 0, 0)"}) !== "") process.exit(2);
if (capture({webkitTextFillColor:"rgba(0, 0, 0, 0)"}) !== "") process.exit(3);
if (capture({webkitTextFillColor:"color(display-p3 1 0 0 / 0)"}) !== "") process.exit(4);
if (capture({filter:"grayscale(1) opacity(0%)"}) !== "") process.exit(5);
if (capture({webkitTextSecurity:"disc"}) !== "") process.exit(6);
if (capture({webkitTextSecurity:"none"}) !== row) process.exit(7);
if (capture({color:"transparent"}) !== "") process.exit(8);
if (capture({webkitTextFillColor:"transparent"}) !== "") process.exit(9);
"""
        self.node(harness, body)

    def test_hidden_dashboard_descendant_text_rejects_the_row(self):
        body = visible._DASHBOARD.replace("EXPECTED_URL", '"page"').replace(
            "COLLECT_ROWS", "for (const cell of cells) if (visible(cell)) rows.push([text(cell)]);")
        harness = r"""
function capture(opacity) {
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100;
    const rect = {left:0, top:0, right:90, bottom:16};
    const child = {parentElement:null, opacity, innerText:"00",
        closest:()=>null, getBoundingClientRect:()=>rect,
        contains:hit=>hit===child, querySelectorAll:()=>[]};
    const cell = {parentElement:null, opacity:"1", innerText:"Grant00",
        closest:()=>null, getBoundingClientRect:()=>rect,
        contains:hit=>hit===cell || hit===child,
        querySelectorAll:s=>s === "*" ? [child] : []};
    child.parentElement = cell;
    const getComputedStyle = el => ({visibility:"visible", display:"block", opacity:el.opacity, color:"black"});
    const cells = [cell];
    const document = {visibilityState:"visible", hasFocus:()=>true,
        elementFromPoint:()=>child};
    const result = BODY;
    return result;
}
const row = '{"rows":[["Grant00"]],"accounts":[]}';
if (capture("1") !== row) process.exit(1);
if (capture("0") !== "") process.exit(2);
"""
        self.node(harness, body)

    def test_hidden_dashboard_descendants_are_found_before_their_ancestors(self):
        body = visible._DASHBOARD.replace("EXPECTED_URL", '"page"').replace(
            "COLLECT_ROWS", "for (const cell of cells) if (visible(cell)) rows.push([text(cell)]);")
        harness = r"""
function capture() {
    let hits = 0;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100;
    const rect = {left:0, top:0, right:90, bottom:16};
    const contains = (el, hit) => {
        for (let p = hit; p; p = p.parentElement) if (p === el) return true;
        return false;
    };
    const cell = {parentElement:null, opacity:"1", innerText:"Grant secret", textContent:"Grant secret",
        closest:()=>null, getBoundingClientRect:()=>rect,
        querySelectorAll:s=>s === "*" ? descendants : []};
    cell.contains = hit => contains(cell, hit);
    const descendants = [];
    let parent = cell;
    for (let i = 0; i < 20; i++) {
        const child = {parentElement:parent, opacity:i === 19 ? "0" : "1", innerText:"secret",
            closest:()=>null, getBoundingClientRect:()=>rect, querySelectorAll:()=>[]};
        child.contains = hit => contains(child, hit);
        descendants.push(child);
        parent = child;
    }
    const deepest = descendants[19];
    const getComputedStyle = el => ({visibility:"visible", display:"block", opacity:el.opacity, color:"black"});
    const cells = [cell];
    const document = {visibilityState:"visible", hasFocus:()=>true,
        elementFromPoint:()=>{ hits++; return deepest; }};
    const result = BODY;
    return {hits, result};
}
const {hits, result} = capture();
if (result !== "") process.exit(1);
// The concealed leaf rejects the row before its 19 visible ancestors are hit-tested.
if (hits !== 1) process.exit(2);
"""
        self.node(harness, body)

    def test_empty_dashboard_elements_skip_descendant_scans(self):
        body = visible._DASHBOARD.replace("EXPECTED_URL", '"page"').replace(
            "COLLECT_ROWS", "for (const cell of cells) if (visible(cell)) rows.push([text(cell)]);")
        harness = r"""
function capture() {
    let scans = 0;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100;
    const rect = {left:0, top:0, right:90, bottom:16};
    const makeCell = innerText => {
        const cell = {parentElement:null, opacity:"1", innerText,
            closest:()=>null, getBoundingClientRect:()=>rect,
            contains:hit=>hit===cell,
            querySelectorAll:()=>{ scans++; return []; }};
        return cell;
    };
    const cells = Array.from({length:20}, (_, i) => makeCell(i % 2 ? "   " : ""));
    cells.push(makeCell("Grant"));
    const getComputedStyle = () => ({visibility:"visible", display:"block", opacity:"1", color:"black"});
    let current = 0;
    const document = {visibilityState:"visible", hasFocus:()=>true,
        elementFromPoint:()=>cells[current++]};
    const result = BODY;
    return {scans, rows:JSON.parse(result).rows};
}
const {scans, rows} = capture();
if (rows.length !== 21 || rows[20][0] !== "Grant") process.exit(1);
if (scans !== 1) process.exit(2);
"""
        self.node(harness, body)

    def test_hidden_text_in_a_blank_dashboard_cell_rejects_the_row(self):
        body = visible._DASHBOARD.replace("EXPECTED_URL", '\"page\"').replace(
            "COLLECT_ROWS", "for (const cell of cells) if (visible(cell)) rows.push([text(cell)]);")
        harness = r"""
function capture() {
    let scans = 0;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100;
    const rect = {left:0, top:0, right:90, bottom:16};
    const child = {parentElement:null, opacity:"1", display:"none", innerText:"secret", textContent:"secret",
        closest:()=>null, getBoundingClientRect:()=>rect,
        contains:hit=>hit===child, querySelectorAll:()=>[]};
    const cell = {parentElement:null, opacity:"1", display:"block", innerText:"", textContent:"secret",
        closest:()=>null, getBoundingClientRect:()=>rect,
        contains:hit=>hit===cell || hit===child,
        querySelectorAll:s=>{ scans++; return s === "*" ? [child] : []; }};
    child.parentElement = cell;
    const getComputedStyle = el => ({visibility:"visible", display:el.display, opacity:el.opacity, color:"black"});
    const cells = [cell];
    const document = {visibilityState:"visible", hasFocus:()=>true,
        elementFromPoint:()=>cell};
    const result = BODY;
    return {scans, result};
}
const {scans, result} = capture();
if (result !== "") process.exit(1);
if (scans !== 1) process.exit(2);
"""
        self.node(harness, body)

    def test_dashboard_cell_length_counts_astral_characters(self):
        body = visible._DASHBOARD.replace("EXPECTED_URL", '"page"').replace(
            "COLLECT_ROWS", "for (const cell of cells) if (visible(cell)) rows.push([text(cell)]);")
        harness = r"""
function capture(innerText) {
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100;
    const rect = {left:0, top:0, right:90, bottom:16};
    const cell = {parentElement:null, opacity:"1", innerText,
        closest:()=>null, getBoundingClientRect:()=>rect, contains:()=>true};
    const getComputedStyle = el => ({visibility:"visible", display:"block", opacity:el.opacity, color:"black"});
    const cells = [cell];
    const document = {visibilityState:"visible", hasFocus:()=>true, elementFromPoint:()=>cell};
    const result = BODY;
    return result;
}
const ok = String.fromCodePoint(0x1F600).repeat(129);
if (capture(ok) !== JSON.stringify({rows:[[ok]], accounts:[]})) process.exit(1);
if (capture(String.fromCodePoint(0x1F600).repeat(257)) !== "") process.exit(2);
"""
        self.node(harness, body)

    def test_unseen_button_does_not_stop_the_account_read(self):
        body = visible._DASHBOARD.replace("EXPECTED_URL", '"page"').replace(
            "COLLECT_ROWS", "rows.push(['ok']);" + visible._BUTTONS)
        harness = r"""
function capture(y, opacity) {
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100;
    const element = (innerText, y, kids = []) => {
        const rect = {left:0, top:y, right:90, bottom:y + 16};
        const el = {parentElement:null, opacity:"1", innerText, closest:()=>null,
            getBoundingClientRect:()=>rect, contains:hit=>hit===el || kids.includes(hit),
            getAttribute:()=>null, querySelector:()=>null, querySelectorAll:()=>kids};
        for (const kid of kids) kid.parentElement = el;
        return el;
    };
    const org = element("Selected Org", 0), span = element("Save", y);
    span.opacity = opacity;
    const other = element("Save", y, [span]);
    const getComputedStyle = el => ({visibility:"visible", display:"block", opacity:el.opacity, color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true,
        querySelectorAll:()=>[org, other], elementFromPoint:(x, at)=>at < 16 ? org : span};
    const result = BODY;
    return result;
}
// The other button is below the window, so it cannot name the account.
if (capture(200, "1") !== '{"rows":[["ok"]],"accounts":["Selected Org"]}') process.exit(1);
// In view, a button with partly hidden text still rejects the reading.
if (capture(40, "0") !== "") process.exit(2);
"""
        self.node(harness, body)

    def test_dashboard_element_without_inner_text_does_not_crash(self):
        body = visible._DASHBOARD.replace("EXPECTED_URL", '"page"').replace(
            "COLLECT_ROWS", "rows.push(['ok']);" + visible._BUTTONS)
        harness = r"""
function capture(label) {
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100;
    const rect = {left:0, top:0, right:90, bottom:16};
    const svg = {parentElement:null, opacity:"1", closest:()=>null,
        getBoundingClientRect:()=>rect, contains:()=>true,
        getAttribute:()=>label, querySelector:()=>null};
    const org = {parentElement:null, opacity:"1", innerText:"Selected Org", closest:()=>null,
        getBoundingClientRect:()=>rect, contains:()=>true,
        getAttribute:()=>null, querySelector:()=>null};
    const getComputedStyle = el => ({visibility:"visible", display:"block", opacity:el.opacity, color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true,
        querySelectorAll:()=>[svg, org], elementFromPoint:()=>svg};
    const result = BODY;
    return result;
}
if (capture(null) !== '{"rows":[["ok"]],"accounts":["Selected Org"]}') process.exit(1);
if (capture("Next page") !== "") process.exit(2);
"""
        self.node(harness, body)

    def test_unreadable_label_does_not_give_its_amount_to_an_earlier_label(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture(middle) {
    let next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    const line = top => ({left:0, top, right:90, bottom:top + 16, width:90, height:16});
    const nodes = [["Promotional credits", [line(0)]], middle, ["$5", [line(48)]]].map(
        ([data, rects, opacity = "1", covered]) => ({data, rects, covered, length:data.length,
            parentElement:{parentElement:root, opacity, closest:()=>null}}));
    const getComputedStyle = el => ({visibility:"visible", opacity:el.opacity, color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null, getClientRects:()=>current.rects}),
        elementFromPoint:(x,y)=>{
            const hit = nodes.find(n => n.rects[0] && x >= n.rects[0].left && x < n.rects[0].right &&
                y >= n.rects[0].top && y < n.rects[0].bottom);
            return hit && !hit.covered ? hit.parentElement : root;
        }};
    const result = BODY;
    return result;
}
const line = top => ({left:0, top, right:90, bottom:top + 16, width:90, height:16});
const read = '[["Promotional credits","$5"]]';
if (capture([" ", []]) !== read || capture(["Not displayed", []]) !== read) process.exit(1);
if (capture(["Expired credits from last year", [line(16), line(32)]]) !== "[]") process.exit(2);
if (capture(["Expired credits", [line(16)], "0"]) !== "[]") process.exit(3);
if (capture(["Expired credits", [line(16)], "1", true]) !== "[]") process.exit(4);
"""
        self.node(harness, body)

    def test_amount_in_another_column_is_not_given_to_the_last_label(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
let hits;
function capture(...items) {
    hits = 0;
    let next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 1000, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    const nodes = items.map(([data, left, top]) => ({data, length:data.length,
        rects:[{left, top, right:left + 40, bottom:top + 16, width:40, height:16}],
        parentElement:{parentElement:root, closest:()=>null}}));
    const getComputedStyle = () => ({visibility:"visible", opacity:"1", color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null, getClientRects:()=>current.rects}),
        elementFromPoint:(x,y)=>{
            const hit = nodes.find(n => x >= n.rects[0].left && x < n.rects[0].right &&
                y >= n.rects[0].top && y < n.rects[0].bottom);
            hits++;
            return hit ? hit.parentElement : root;
        }};
    const result = BODY;
    return result;
}
const paid = ["Paid credits", 0, 0], promo = ["Promotional credits", 50, 0];
const read = '[["Promotional credits","$5"]]';
// Tight line boxes can overlap by a few pixels.
for (const top of [14, 20])
    if (capture(paid, promo, ["$100", 0, top], ["$5", 50, top]) !== "[]") process.exit(1);
if (capture(promo, ["$5", 50, 20]) !== read) process.exit(2);
if (capture(["Promotional credits", 0, 0], ["$5", 50, 0]) !== read) process.exit(3);
for (const gap of ["", " ", "\u00a0"]) {
    const label = ["Promotional credits" + gap + ":", 50, 0];
    if (capture(label, ["$5", 50, 20]) !== read) process.exit(4);
    if (capture(label, ["$5", 0, 20]) !== "[]") process.exit(5);
}
const pairs = [];
for (let top = 0; top < 800; top += 40)
    pairs.push(["Paid credits", 0, top], ["$100", 50, top + 20]);
if (capture(...pairs, ["Promotional credits", 50, 800], ["$5", 50, 820]) !== read) process.exit(6);
// Only the matching label and amount need hit tests.
if (hits !== 2) process.exit(7);
"""
        self.node(harness, body)

    def test_nested_amount_on_the_same_line_is_paired_with_its_label(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture() {
    let next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    const container = {parentElement:root, closest:()=>null};
    const nested = {parentElement:container, closest:()=>null};
    const box = (left, right) => ({left, top:0, right, bottom:16, width:right - left, height:16});
    const nodes = [
        {data:"Promotional credits", length:19, rects:[box(0, 50)], parentElement:container},
        {data:"$5", length:2, rects:[box(55, 90)], parentElement:nested},
    ];
    const getComputedStyle = () => ({visibility:"visible", opacity:"1", color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null, getClientRects:()=>current.rects}),
        elementFromPoint:(x,y)=>{
            const hit = nodes.find(n => x >= n.rects[0].left && x < n.rects[0].right &&
                y >= n.rects[0].top && y < n.rects[0].bottom);
            return hit ? hit.parentElement : root;
        }};
    const result = BODY;
    return result;
}
if (capture() !== '[["Promotional credits","$5"]]') process.exit(1);
"""
        self.node(harness, body)

    def test_incomplete_or_paginated_focused_grant_tables_are_not_evidence(self):
        # Run just the fixed local table projection against synthetic rows.
        # No AppleScript, browser, extension, live page or network access.
        body = visible._TABLE.replace("HEADERS", '["Received","State","Balance","Expires"]')
        harness = r"""
const cell = value => ({value, colSpan:1, rowSpan:1, getAttribute:()=>null, querySelector:()=>null});
const row = () => ({cells:["Jan 1, 2031","Active","$4 / $10","Feb 1, 2031"].map(cell),
    getAttribute:()=>null, querySelector:()=>null});
let checks, scans;
function project(change) {
    checks = 0;
    scans = 0;
    const visible = item => { checks++; return !item.hidden; };
    const text = item => item.value;
    const rows=[], accounts=[], first=row(), second=row();
    const grantTable={
      get rows() {
          const bodyRows = this.tBodies.flatMap(b => b.items || b.rows);
          return this.tHead.rows.concat(bodyRows, this.tFoot ? this.tFoot.rows : []);
      },
      tHead:{rows:[{cells:["Received","State","Balance","Expires"].map(cell), getAttribute:()=>null}]},
      tBodies:[{rows:[first,second]}], closest:()=>null, querySelector:()=>null, getAttribute:()=>null
    };
    const control={value:"Example",getAttribute:()=>null,querySelector:()=>null,closest:()=>null};
    const document={querySelectorAll:s=>{
        scans++;
        if (s==="table") return [grantTable];
        if (control.tagName!=="A") return s.startsWith("button")?[control]:[];
        const tokens=control.getAttribute("rel").toLowerCase().split(/\s+/);
        return tokens.some(t=>s.includes('a[rel~="'+t+'" i]'))?[control]:[];
    }};
    change(grantTable,second,control);
    BODY
    return rows;
}
if (project(()=>{}).length !== 2) process.exit(1);
if (project(t => t.tFoot = {rows:[]}).length !== 2) process.exit(22);
if (project(t => t.tFoot = {rows:[row()]}) !== "") process.exit(23);
for (const bodies of [[], [{rows:[]}, {rows:[]}]]) {
    const empty = project(t => t.tBodies = bodies);
    if (scans !== 1 || empty !== "") process.exit(13);
}
const sections = Array.from({length:20}, () => ({
    reads:0, items:[row()],
    get rows() { this.reads++; return this.items; }
}));
if (project(t => t.tBodies = sections).length !== 20 ||
    sections.some(body => body.reads !== 1)) process.exit(12);
const withColumns = value => t => {
    t.getAttribute = name => name === "aria-colcount" ? value : null;
};
if (project(withColumns("4")).length !== 2) process.exit(10);
for (const value of ["3", "5", "-1"])
    if (project(withColumns(value)) !== "") process.exit(11);
for (const header of [false, true]) {
    const withIndex = (start, balance, attribute = "aria-colindex") => (t, r) => {
        const row = header ? t.tHead.rows[0] : r;
        row.getAttribute = name => name === attribute ? start : null;
        row.cells[2].getAttribute = name => name === attribute ? balance : null;
    };
    if (project(withIndex("1", "3")).length !== 2) process.exit(14);
    if (project(withIndex("2", null)) !== "") process.exit(15);
    if (project(withIndex(null, "4")) !== "") process.exit(16);
    const index = header ? "1" : "3";
    if (project(withIndex(index, index, "aria-rowindex")).length !== 2) process.exit(17);
    if (project(withIndex("2", null, "aria-rowindex")) !== "") process.exit(18);
    if (project(withIndex(index, "2", "aria-rowindex")) !== "") process.exit(19);
    for (const attr of ["aria-colspan", "aria-rowspan"]) {
        if (project(withIndex(null, "1", attr)).length !== 2) process.exit(20);
        for (const span of ["0", "2", ""])
            if (project(withIndex(null, span, attr)) !== "") process.exit(21);
    }
}
for (const selector of ["progress", '[role="progressbar"]'])
    if (project(t=>t.querySelector=s=>s.split(",").includes(selector)) !== "") process.exit(9);
const link = rel => (_,r,c) => {
    c.tagName = "A";
    c.getAttribute = name => name === "rel" ? rel : null;
};
for (const rel of ["nofollow NEXT", "PREV\talternate", "previous", "nofollow PREVIOUS alternate"])
    if (project(link(rel)) !== "") process.exit(5);
if (project(link("next-page preview previous-page")).length !== 2) process.exit(6);
"""
        self.node(harness, body.replace("ACCOUNT_CHECK", ""))
        body = body.replace("ACCOUNT_CHECK", visible._BUTTONS)
        harness += r"""
for (const bad of [
  (_,r)=>r.hidden=true, (_,r)=>r.cells[1].hidden=true, (_,r)=>r.cells[2].rowSpan=2,
  t=>t.tHead.rows[0].cells[2].colSpan=2,
  (_,r)=>r.getAttribute=()=>"9", t=>t.getAttribute=()=>"7",
  t=>t.closest=s=>s.includes("aria-busy"), t=>t.closest=s=>s.includes("form"),
  t=>t.querySelector=s=>s.includes("form"), t=>t.querySelector=()=>true, (_,r,c)=>c.value="Next page",
  (_,r,c)=>{ c.value="Load more"; c.closest=s=>s.includes("table"); },
  (_,r,c)=>c.value="Page 2",
  (_,r,c)=>{ c.value="Next page"; c.closest=s=>s.includes("form"); },
  (_,r,c)=>{ c.value=""; c.getAttribute=()=>" Next\n  page "; },
]) if (project(bad)!=="") process.exit(2);
const more = (count, total = null) => t => {
    t.tBodies.push({rows:Array.from({length:count}, row)});
    t.getAttribute = name => name === "aria-rowcount" ? total : null;
};
if (project(more(18, "21")).length !== 20) process.exit(7);
if (project(more(18, "22")) !== "" || checks !== 5) process.exit(8);
if (project(more(30)).length !== 32) process.exit(3);
// Only the four headers and the table itself need visibility checks.
if (project(more(31)) !== "" || checks !== 5) process.exit(4);
"""
        self.node(harness, body)

    def test_non_matching_tables_skip_visibility_checks(self):
        body = visible._TABLE.replace("HEADERS", '["Received","State","Balance","Expires"]')
        body = body.replace("ACCOUNT_CHECK", "")
        harness = r"""
let list;
function project(ambiguous = false) {
    let checks = 0;
    const cell = value => ({value, colSpan:1, rowSpan:1, getAttribute:()=>null, querySelector:()=>null});
    const makeTable = headers => ({
        get rows() { return this.head.rows.concat(this.tBodies[0].rows); },
        reads:0, head:{rows:[{cells:headers.map(cell), getAttribute:()=>null}]},
        get tHead() { this.reads++; return this.head; },
        tBodies:[{rows:[{cells:["Jan 1, 2031","Active","$4 / $10","Feb 1, 2031"].map(cell),
            getAttribute:()=>null, querySelector:()=>null}]}],
        closest:()=>null, querySelector:()=>null, getAttribute:()=>null
    });
    const visible = () => { checks++; return true; };
    const text = item => item.value;
    const rows = [], accounts = [];
    list = [];
    for (let i = 0; i < 20; i++) list.push(makeTable(["Date", "Amount", "Status", "Notes"]));
    for (let i = 0; i < 40; i++) list.push(makeTable(["Received", "State", "Balance", "Notes"]));
    const grant = () => makeTable(["Received", "State", "Balance", "Expires"]);
    if (ambiguous) list.unshift(grant(), grant());
    else list.push(grant());
    const document = {querySelectorAll:s => s === "table" ? list : []};
    BODY
    if (list.some(table => table.reads !== 1)) process.exit(3);
    return {checks, count:rows.length};
}
const {checks, count} = project();
if (count !== 1) process.exit(1);
// 4 header cells, 1 table, 1 body row, and 4 body cells for the matching table only.
if (checks !== 10) process.exit(2);
// Two visible matches rule out a unique table regardless of the remaining headers.
if (project(true) !== "") process.exit(4);
if (list.reduce((n, table) => n + table.reads, 0) !== 2) process.exit(5);
"""
        self.node(harness, body)

    def test_hidden_tables_skip_cell_visibility_checks(self):
        body = visible._TABLE.replace("HEADERS", '["Received","State","Balance","Expires"]')
        body = body.replace("ACCOUNT_CHECK", "")
        harness = r"""
let checks = 0;
function project() {
    const cell = value => ({value, colSpan:1, rowSpan:1, getAttribute:()=>null, querySelector:()=>null});
    const makeTable = () => ({table:true,
      tHead:{rows:[{cells:["Received","State","Balance","Expires"].map(cell), getAttribute:()=>null}]},
      tBodies:[{rows:[{cells:["Jan 1, 2031","Active","$4 / $10","Feb 1, 2031"].map(cell),
          getAttribute:()=>null, querySelector:()=>null}]}],
      closest:()=>null, querySelector:()=>null, getAttribute:()=>null
    });
    const visible = el => { checks++; return !el.table; };
    const text = item => item.value;
    const rows = [], accounts = [];
    const list = [];
    for (let i = 0; i < 20; i++) list.push(makeTable());
    const document = {querySelectorAll:s => s === "table" ? list : []};
    BODY
    return rows;
}
if (project() !== "") process.exit(1);
if (checks !== 20) process.exit(2);
"""
        self.node(harness, body)

    def test_account_buttons_share_the_pagination_scan(self):
        body = visible._TABLE.replace("HEADERS", '["Received","State","Balance","Expires"]')
        body = body.replace("ACCOUNT_CHECK", visible._BUTTONS)
        harness = r"""
function project() {
    let scans = 0;
    const cell = value => ({value, colSpan:1, rowSpan:1, getAttribute:()=>null, querySelector:()=>null});
    const visible = () => true;
    const text = item => item.value;
    const rows = [], accounts = [];
    const grantTable = {
      get rows() { return this.tHead.rows.concat(this.tBodies[0].rows); },
      tHead:{rows:[{cells:["Received","State","Balance","Expires"].map(cell), getAttribute:()=>null}]},
      tBodies:[{rows:[{cells:["Jan 1, 2031","Active","$4 / $10","Feb 1, 2031"].map(cell),
          getAttribute:()=>null, querySelector:()=>null}]}],
      closest:()=>null, querySelector:()=>null, getAttribute:()=>null
    };
    const control = {value:"Example", getAttribute:()=>null, querySelector:()=>null, closest:()=>null};
    const document = {querySelectorAll:s => {
        scans++;
        return s === "table" ? [grantTable] : s.startsWith("button") ? [control] : [];
    }};
    BODY
    return {scans, count:rows.length, accounts};
}
const {scans, count, accounts} = project();
if (count !== 1 || JSON.stringify(accounts) !== '["Example"]') process.exit(1);
if (scans !== 2) process.exit(2);
"""
        self.node(harness, body)

    def test_account_offered_in_an_open_menu_is_not_the_selected_one(self):
        harness = r"""
const button = (value, role) => ({value, getAttribute:()=>null, querySelector:()=>null,
    closest:s => role && s.includes('[role="' + role + '"]') ? {} : null});
function project(...buttons) {
    const visible = () => true, text = b => b.value, accounts = [];
    const document = {querySelectorAll:() => buttons};
    BODY
    return JSON.stringify(accounts);
}
if (project(button("Selected Org")) !== '["Selected Org"]') process.exit(1);
for (const role of ["menu", "listbox"]) {
    const items = [button("Selected Org", role), button("Another Org", role)];
    if (project(button("Selected Org"), ...items) !== '["Selected Org"]') process.exit(2);
    if (project(...items) !== "[]") process.exit(3);
}
const astral = String.fromCodePoint(0x1F600).repeat(65);
if (project(button(astral)) !== JSON.stringify([astral])) process.exit(4);
"""
        self.node(harness, visible._BUTTONS)

    def test_irrelevant_buttons_skip_visibility_checks(self):
        harness = r"""
function project() {
    let checks = 0;
    const button = (value, area, child) => ({value, reads:0,
        querySelector:s => child && s.includes(child) ? {} : null,
        getAttribute(name) {
            if (name === "aria-label") this.reads++;
            return null;
        },
        closest:s => area && s.includes(area) ? {} : null});
    const visible = () => { checks++; return true; };
    const text = b => b.value, accounts = [];
    const buttons = [button("Selected Org", '[aria-busy="false"]'),
                     button("Previous Org", '[aria-busy="true"]'),
                     button("Other Org", '[aria-selected="false" i]'),
                     button("Pressed Org", '[aria-pressed="true" i]'),
                     button("Unpressed Org", '[aria-pressed="false" i]'),
                     button("Mixed Org", '[aria-pressed="mixed" i]'),
                     button("Loading Org", null, '[aria-busy="true"]')];
    for (let i = 0; i < 10; i++) {
        buttons.push(button("Action " + i, "table"));
        buttons.push(button("Submit " + i, "form"));
        buttons.push(button("Option " + i, '[role="menu"]'));
        buttons.push(button(""));
    }
    const document = {querySelectorAll:() => buttons};
    BODY
    if (buttons.some(b => b.reads !== 1)) process.exit(3);
    return {checks, accounts};
}
const {checks, accounts} = project();
if (JSON.stringify(accounts) !== '["Selected Org","Pressed Org"]') process.exit(1);
if (checks !== 2) process.exit(2);
"""
        self.node(harness, visible._BUTTONS)

    def test_meter_without_a_reset_does_not_hide_the_only_known_one(self):
        harness = r"""
const all = e => [e, ...e.kids.flatMap(all)];
const node = (text, ...kids) => {
    const self = {text, kids, querySelectorAll:s => all(self).filter(e =>
        e.meter && (!e.selector || s.split(",").includes(e.selector))),
        closest(s) {
            if (!s.includes("busy")) return panel;
            for (let e = self; e; e = e.parentElement) if (e.busy) return e;
            return null;
        },
        querySelector:s => s.includes("busy") && all(self).find(e => e.busy) || null,
        get innerText() { return all(self).map(e => e.text).filter(Boolean).join("\n"); }};
    for (const kid of kids) kid.parentElement = self;
    return self;
};
const meter = () => Object.assign(node("38% used"), {meter:true,
    getAttribute(name) {
        if (name !== "aria-valuetext") return null;
        reads++;
        return "38% used";
    }});
const card = (name, reset) => node("", node(name), meter(), node(reset));
let panel, loading = false, scans, reads, meterChecks;
function project(...cards) {
    const visible = e => { if (e.meter) meterChecks++; return true; };
    const clean = s => s.trim(), text = e => e.text, rows = [];
    const group = node("", ...cards), scan = group.querySelectorAll;
    scans = 0;
    reads = 0;
    meterChecks = 0;
    group.querySelectorAll = s => { scans++; return scan(s); };
    panel = node("", group);
    node("", panel).busy = loading;
    const meters = panel.querySelectorAll;
    panel.querySelectorAll = s => s.startsWith("h1") ? [node("Usage")] : meters(s);
    const document = {querySelectorAll:() => [panel]};
    BODY
    return JSON.stringify(rows);
}
const week = () => card("This week", "Resets Monday 3:30 PM");
const read = '[["This week","38% used","Resets Monday 3:30 PM"]]';
if (project(week(), card("Extra usage", "")) !== read) process.exit(1);
if (project(card("Extra usage", ""), week()) !== read) process.exit(2);
const incomplete = Array.from({length:20}, () => card("Extra usage", ""));
if (project(...incomplete, week()) !== read) process.exit(6);
if (scans !== 1) process.exit(7);
if (reads !== 1) process.exit(9);
if (meterChecks !== 21) process.exit(11);
// A reset beside another meter says nothing about a card that is still loading.
if (project(card("This week", ""), card("Extra usage", "Resets Monday 3:30 PM")) !== "[]") process.exit(3);
// A native meter or a non-div ARIA meter also makes the reset ambiguous.
for (const selector of ["meter", '[role="meter"]']) {
    const other = node("", Object.assign(meter(), {selector}), node("Resets Monday 3:30 PM"));
    if (project(card("This week", ""), other) !== "[]") process.exit(8);
    other.text = "This week";
    if (project(other) !== read) process.exit(10);
}
// A page that says it is loading can show 0% before the real number.
if (project(week(), Object.assign(card("Extra usage", ""), {busy:true})) !== "") process.exit(4);
loading = true;
if (project(week()) !== "") process.exit(5);
"""
        self.node(harness, visible._METERS)

    def test_usage_dialogs_stop_at_the_second_visible_match(self):
        harness = r"""
let scans = 0;
function project() {
    const dialogs = Array.from({length:20}, () => ({
        querySelectorAll() { scans++; return [{closest:() => this}]; }
    }));
    const text = () => "Usage", visible = e => e !== dialogs[0];
    const document = {querySelectorAll:() => dialogs};
    BODY
}
if (project() !== "") process.exit(1);
// The first dialog is hidden. The next two rule out a unique match.
if (scans !== 3) process.exit(2);
"""
        self.node(harness, visible._METERS)

    def test_non_matching_dialogs_skip_visibility_checks(self):
        harness = r"""
function project() {
    let checks = 0;
    const all = e => [e, ...e.kids.flatMap(all)];
    const node = (text, ...kids) => {
        const self = {text, kids, querySelectorAll:() => all(self).filter(e => e.meter),
            closest(s) {
                if (s.includes("busy")) return null;
                for (let e = self; e; e = e.parentElement) if (e.dialog) return e;
                return null;
            },
            querySelector:() => null,
            get innerText() { return all(self).map(e => e.text).filter(Boolean).join("\n"); }};
        for (const kid of kids) kid.parentElement = self;
        return self;
    };
    const makeDialog = (headings, ...cards) => {
        const d = node("", ...headings, ...cards);
        d.dialog = true;
        const meters = d.querySelectorAll;
        d.querySelectorAll = s => s.startsWith("h1") ? headings : meters();
        return d;
    };
    const visible = () => { checks++; return true; };
    const clean = s => s.trim(), text = e => e.text, rows = [];
    const list = [];
    for (let i = 0; i < 20; i++) list.push(makeDialog([node("Settings")]));
    const headings = [];
    for (let i = 0; i < 20; i++) headings.push(node("Plan " + i));
    headings.push(node("Usage"));
    const meter = Object.assign(node(""), {meter:true, getAttribute:() => "38% used"});
    const card = node("", node("This week"), meter, node("Resets Monday 3:30 PM"));
    list.push(makeDialog(headings, card));
    const document = {querySelectorAll:() => list};
    BODY
    return {checks, count:rows.length};
}
const {checks, count} = project();
if (count !== 1) process.exit(1);
// 1 matching heading, 1 matching dialog, 1 meter, and 1 card only.
if (checks !== 4) process.exit(2);
"""
        self.node(harness, visible._METERS)

    def test_nested_dialog_meters_skip_visibility_checks(self):
        harness = r"""
function project() {
    let checks = 0;
    const all = e => [e, ...e.kids.flatMap(all)];
    const node = (text, ...kids) => {
        const self = {text, kids, querySelectorAll:() => all(self).filter(e => e.meter),
            closest(s) {
                if (s.includes("busy")) return null;
                for (let e = self; e; e = e.parentElement) if (e.dialog) return e;
                return null;
            },
            querySelector:() => null,
            get innerText() { return all(self).map(e => e.text).filter(Boolean).join("\n"); }};
        for (const kid of kids) kid.parentElement = self;
        return self;
    };
    const makeDialog = (headings, ...kids) => {
        const d = node("", ...headings, ...kids);
        d.dialog = true;
        const meters = d.querySelectorAll;
        d.querySelectorAll = s => s.startsWith("h1") ? headings : meters();
        return d;
    };
    const visible = () => { checks++; return true; };
    const clean = s => s.trim(), text = e => e.text, rows = [];
    const nestedMeters = [];
    for (let i = 0; i < 20; i++)
        nestedMeters.push(Object.assign(node(""), {meter:true, getAttribute:() => "10% used"}));
    const nested = makeDialog([node("Details")], ...nestedMeters);
    const meter = Object.assign(node(""), {meter:true, getAttribute:() => "38% used"});
    const card = node("", node("This week"), meter, node("Resets Monday 3:30 PM"));
    const outer = makeDialog([node("Usage")], card, nested);
    const document = {querySelectorAll:() => [outer, nested]};
    BODY
    return {checks, count:rows.length};
}
const {checks, count} = project();
if (count !== 1) process.exit(1);
// 1 matching heading, 1 matching dialog, 1 meter, and 1 card only.
if (checks !== 4) process.exit(2);
"""
        self.node(harness, visible._METERS)

    def test_meter_card_with_form_or_iframe_is_ignored(self):
        harness = r"""
const all = e => [e, ...e.kids.flatMap(all)];
const node = (text, ...kids) => {
    const self = {text, kids, querySelectorAll:() => all(self).filter(e => e.meter),
        closest(s) {
            for (let e = self; e; e = e.parentElement) {
                if (e.tag && s.split(",").includes(e.tag)) return e;
            }
            return null;
        },
        querySelector:s => all(self).find(e => e.tag && s.split(",").includes(e.tag)) || null,
        get innerText() { return all(self).map(e => e.text).filter(Boolean).join("\n"); }};
    for (const kid of kids) kid.parentElement = self;
    return self;
};
const meter = () => Object.assign(node(""), {meter:true, getAttribute:() => "38% used"});
const form = child => Object.assign(node("", child), {tag:"form"});
function project(extra, wrap, resetTag) {
    const visible = () => true, clean = s => s.trim(), text = e => e.text, rows = [];
    const reset = Object.assign(node("Resets Monday 3:30 PM"), {tag:resetTag});
    const card = node("", node("This week"), meter(), reset, ...(extra ? [extra] : []));
    const heading = node("Usage");
    const panel = node("", heading, wrap === "card" ? form(card) : card);
    panel.tag = wrap === "native" ? "dialog" : '[role="dialog"]';
    if (wrap === "nested") card.tag = "dialog";
    if (wrap === "dialog") form(panel);
    const meters = panel.querySelectorAll;
    panel.querySelectorAll = s => s.startsWith("h1") ? [heading] : meters();
    const document = {querySelectorAll:s => all(panel).filter(e => s.split(",").includes(e.tag))};
    BODY
    return JSON.stringify(rows);
}
const read = '[["This week","38% used","Resets Monday 3:30 PM"]]';
if (project() !== read || project(null, "native") !== read) process.exit(1);
if (project(null, "nested") !== "[]") process.exit(5);
for (const tag of ["dialog", '[role="dialog"]'])
    if (project(null, null, tag) !== "[]") process.exit(6);
for (const tag of ["form", "iframe"]) {
    if (project(Object.assign(node(""), {tag})) !== "[]") process.exit(2);
}
if (project(null, "card") !== "[]") process.exit(3);
if (project(null, "dialog") !== "") process.exit(4);
"""
        self.node(harness, visible._METERS)

    def test_meter_ancestor_without_inner_text_does_not_crash(self):
        harness = r"""
const all = e => [e, ...e.kids.flatMap(all)];
const node = (text, ...kids) => {
    const self = {text, kids, querySelectorAll:() => all(self).filter(e => e.meter),
        closest:s => s.includes("busy") ? null : panel,
        querySelector:() => null,
        get innerText() { return all(self).map(e => e.text).filter(Boolean).join("\n"); }};
    for (const kid of kids) kid.parentElement = self;
    return self;
};
let panel;
function project() {
    const meter = Object.assign(node(""), {meter:true, getAttribute:() => "38% used"});
    const wrapper = node("", meter);
    delete wrapper.innerText;
    const card = node("", node("This week"), wrapper, node("Resets Monday 3:30 PM"));
    panel = node("", card);
    const meters = panel.querySelectorAll;
    panel.querySelectorAll = s => s.startsWith("h1") ? [node("Usage")] : meters();
    const visible = () => true, clean = s => s.trim(), text = e => e.text, rows = [];
    const document = {querySelectorAll:() => [panel]};
    BODY
    return JSON.stringify(rows);
}
if (project() !== '[["This week","38% used","Resets Monday 3:30 PM"]]') process.exit(1);
"""
        self.node(harness, visible._METERS)

    def test_claude_usage_is_read_at_each_of_its_addresses(self):
        harness = r"""
const ObjC = {import() {}, unwrap:x => x};
const $ = {NSWorkspace:{sharedWorkspace:{frontmostApplication:{bundleIdentifier:"com.apple.Safari"}}}};
let address, moved;
const tab = {url:() => address, index:() => 1};
const Application = () => ({running:() => true, windows:[{currentTab:tab, id:() => 7}],
    doJavaScript(script) {
        if (!script.includes("location.href === " + JSON.stringify(address))) process.exit(1);
        address = moved || address;
        return '{"rows":[["This week"]],"accounts":[]}';
    }});
BODY
function read(url, then) {
    address = url;
    moved = then;
    return run(["safari", URLS]);
}
const chat = "https://claude.ai/new", usage = chat + "#settings/usage";
for (const url of [chat, usage, "https://claude.ai/settings/usage"]) if (read(url) !== '[["This week"]]') process.exit(2);
for (const url of [chat + "#settings", "https://claude.ai/chat/1"]) if (read(url) !== "") process.exit(3);
if (read(chat, usage) !== "") process.exit(4);
if (read(chat, "https://claude.ai/chat/1") !== "") process.exit(5);
""".replace("URLS", json.dumps(visible._PROFILES["claude"][0]))
        self.node(harness, visible._PROGRAMS["claude", False])

    def test_frontmost_browser_without_windows_returns_empty(self):
        harness = r"""
const ObjC = {import() {}, unwrap:x => x};
const $ = {NSWorkspace:{sharedWorkspace:{frontmostApplication:{bundleIdentifier:"com.apple.Safari"}}}};
const Application = () => ({running:() => true, windows:[]});
BODY
if (run(["safari", URLS]) !== "") process.exit(1);
""".replace("URLS", json.dumps(visible._PROFILES["claude"][0]))
        self.node(harness, visible._PROGRAMS["claude", False])

    def test_missing_frontmost_application_returns_empty(self):
        harness = r"""
const ObjC = {import() {}, unwrap:x => x};
const $ = {NSWorkspace:{sharedWorkspace:{frontmostApplication:null}}};
const Application = () => { process.exit(2); };
BODY
if (run(["safari", URLS]) !== "") process.exit(1);
""".replace("URLS", json.dumps(visible._PROFILES["claude"][0]))
        self.node(harness, visible._PROGRAMS["claude", False])

    def test_malformed_browser_output_is_not_evidence(self):
        harness = r"""
const ObjC = {import() {}, unwrap:x => x};
const $ = {NSWorkspace:{sharedWorkspace:{frontmostApplication:{bundleIdentifier:"com.apple.Safari"}}}};
const tab = {url:() => "https://claude.ai/new", index:() => 1};
const Application = () => ({running:() => true, windows:[{currentTab:tab, id:() => 7}],
    doJavaScript() { return "not json"; }});
BODY
if (run(["safari", URLS]) !== "") process.exit(1);
""".replace("URLS", json.dumps(visible._PROFILES["claude"][0]))
        self.node(harness, visible._PROGRAMS["claude", False])

    def test_non_object_dashboard_output_returns_empty(self):
        harness = r"""
const ObjC = {import() {}, unwrap:x => x};
const $ = {NSWorkspace:{sharedWorkspace:{frontmostApplication:{bundleIdentifier:"com.apple.Safari"}}}};
const tab = {url:() => "https://claude.ai/new", index:() => 1};
let reply;
const Application = () => ({running:() => true, windows:[{currentTab:tab, id:() => 7}],
    doJavaScript() { return reply; }});
BODY
for (const bad of ["null", "[]", "{}"]) {
    reply = bad;
    if (run(["safari", URLS]) !== "") process.exit(1);
}
""".replace("URLS", json.dumps(visible._PROFILES["claude"][0]))
        self.node(harness, visible._PROGRAMS["claude", False])


class VisibleTests(unittest.TestCase):
    def setUp(self):
        self.args = ["--browser", "chrome", "--url", URL, "--label", LABEL,
                     "--window", "promo", "--reset-at", str(RESET)]
        self.spawn = self.mock("visible.subprocess.Popen")
        self.child = self.spawn.return_value.__enter__.return_value
        self.child.wait.return_value = 0
        self.read = self.mock("visible.os.read", return_value=b"$12.34\n")
        streams = {}

        def read(fd, count):
            key = self.spawn.call_count
            if key not in streams:
                streams[key] = self.read.return_value
            data, streams[key] = streams[key][:count], streams[key][count:]
            return data

        self.read.side_effect = read
        self.clock = self.mock("visible.time.time", return_value=NOW)
        self.mock("visible.sys.platform", "darwin")

    def mock(self, *args, **kwargs):
        context = patch(*args, **kwargs)
        self.addCleanup(context.stop)
        return context.start()

    def observe(self, mode=AMOUNT, expected=None,
                error=NO_OBSERVATION):
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            code = visible.main(self.args + mode)
        if expected is None:
            self.assertEqual(code, 1)
            self.assertEqual(out.getvalue(), "")
            self.assertEqual(err.getvalue(),
                             error)
            return
        self.assertEqual(code, 0, err.getvalue())
        self.assertEqual(err.getvalue(), "")
        self.assertEqual(json.loads(out.getvalue()), {
            "version": 1, "observed_at": NOW,
            "windows": {"promo": {"remaining_bps": expected, "reset_at": RESET}},
        })

    def test_only_fixed_script_and_explicit_arguments(self):
        self.observe(expected=246)
        self.args[1] = "safari"
        self.args[3] = "https://claude.ai/settings/usage"
        self.args[5] = "PROMOTIONAL CREDITS REMAINING"
        self.observe(expected=246)
        first, second = self.spawn.call_args_list
        self.assertEqual(first.args[0][:-3], second.args[0][:-3])
        self.assertEqual(first.args[0][-3:], ["chrome", URL, "stdin"])
        self.assertEqual(second.args[0][-3:], ["safari", self.args[3], "stdin"])
        self.assertNotIn(LABEL, first.args[0][4])
        self.assertEqual(first.kwargs["stdin"], subprocess.PIPE)
        self.assertEqual(first.kwargs["stderr"], subprocess.DEVNULL)
        self.assertEqual(set(first.kwargs["env"]), {"PATH"})
        self.assertEqual(self.child.wait.call_args.kwargs, {"timeout": 5})

    def test_private_label_never_reaches_the_browser_command_line(self):
        visible.read_visible("chrome", URL, PRIVATE)
        argv = self.spawn.call_args.args[0]
        self.assertTrue(all(PRIVATE not in word for word in argv))
        self.assertEqual(argv[-1], "stdin")
        self.assertEqual(self.child.stdin.write.call_args.args[0],
                         json.dumps([PRIVATE], separators=(",", ":")).encode() + b"\n")

    def test_untrusted_label_never_reaches_the_browser_command(self):
        for label in ("", " credits", "Promotional credits\n", "a" * 97,
                      "credits;rm"):
            with self.assertRaises(ValueError):
                visible.read_visible("chrome", URL, label)
        self.spawn.assert_not_called()

    def test_broken_input_pipe_kills_osascript_before_context_exit(self):
        def check_exit(*args):
            self.child.kill.assert_called_once_with()

        self.spawn.return_value.__exit__.side_effect = check_exit
        for method in ("write", "close"):
            self.child.kill.reset_mock()
            with patch.object(self.child.stdin, method, side_effect=BrokenPipeError(PRIVATE)):
                with self.assertRaises(visible._ReadFailed) as caught:
                    visible.read_visible("chrome", URL, PRIVATE)
                self.assertIsNone(caught.exception.__context__)

    def test_read_visible_timeout_keeps_the_label_private(self):
        def wait(timeout):
            raise subprocess.TimeoutExpired(self.spawn.call_args.args[0], timeout)

        self.child.wait.side_effect = wait
        with self.assertRaises(subprocess.TimeoutExpired) as caught:
            visible.read_visible("chrome", URL, PRIVATE)
        self.assertNotIn(PRIVATE, str(caught.exception))
        self.assertNotIn(PRIVATE, repr(caught.exception))
        self.assertEqual(caught.exception.timeout, 5)
        self.assertIsNone(caught.exception.__context__)

        self.child.kill.side_effect = OSError("kill failed")
        with self.assertRaises(visible._ReadFailed) as caught:
            visible.read_visible("chrome", URL, PRIVATE)
        self.assertNotIn(PRIVATE, repr(caught.exception))
        self.assertIsNone(caught.exception.__context__)

    def test_read_visible_decode_error_keeps_browser_output_private(self):
        self.read.return_value = PRIVATE.encode() + b"\xff\n"
        with self.assertRaises(ValueError) as caught:
            visible.read_visible("chrome", URL, LABEL)
        self.assertNotIn(PRIVATE, str(caught.exception))
        self.assertNotIn(PRIVATE, repr(caught.exception))
        self.assertIsNone(caught.exception.__context__)

    def test_read_visible_explains_invalid_arguments(self):
        cases = (
            ("firefox", URL, LABEL, "^Unsupported browser\\. Use 'chrome' or 'safari'\\.$"),
            ("chrome", "https://example.com/usage", LABEL,
             "^Unsupported URL\\. Use an exact URL from PAGES\\.$"),
            ("chrome", URL, "bad;label",
             "^Invalid label\\. Use 1 to 96 ASCII letters, digits, spaces, parentheses, "
             "slashes, dots, underscores or hyphens, start with a letter or digit, and use "
             "no leading or trailing whitespace\\.$"),
        )
        for browser, url, label, pattern in cases:
            with self.assertRaisesRegex(ValueError, pattern):
                visible.read_visible(browser, url, label)
        self.spawn.assert_not_called()

    def test_exact_page_only(self):
        for url in (URL.upper(), URL + "/", URL + "?secret=" + PRIVATE, URL + "#billing",
                    URL.replace("https:", "http:"), URL.replace(".com/", ".com.example/"),
                    URL.replace("platform.", "user@platform."), "https://example.com/usage"):
            self.args[3] = url
            self.observe(error=INVALID_OPTIONS)
        self.spawn.assert_not_called()

    def test_limit_cents_range_is_explained_before_automation(self):
        for limit in ("", "500.00", "$500", PRIVATE, "-1", "0", str(10**14 + 1)):
            self.observe(["--limit-cents", limit], error=(
                "Invalid --limit-cents. Use the original grant amount in whole cents "
                "(1 to 100000000000000) and retry.\n"))
        self.spawn.assert_not_called()
        self.read.return_value = b"$0\n"
        for limit in ("1", str(10**14)):
            self.observe(["--limit-cents", limit], expected=0)

    def test_reject_bad_options_before_automation(self):
        for mode in ([], AMOUNT + ["--percent-used"],
                     AMOUNT + ["--url", URL], AMOUNT + ["--limit-cents=100"],
                     ["--unknown", PRIVATE]):
            self.observe(mode, error=INVALID_OPTIONS)
        previous = self.args[1]
        self.args[1] = "CHROME"
        self.observe(error=INVALID_OPTIONS)
        self.args[1] = previous
        self.spawn.assert_not_called()

    def test_invalid_window_explains_the_name_format(self):
        for name in ("", "This week", "../private", "café", "a" * 97):
            self.args[7] = name
            self.observe(error=("Invalid --window. Use 1 to 96 ASCII letters, digits, hyphens or "
                                "underscores and retry.\n"))
        self.spawn.assert_not_called()

    def test_invalid_label_explains_the_allowed_format(self):
        for label in ("", " credits", "Promotional credits\n", "a" * 97, "credits;rm"):
            self.args[5] = label
            self.observe(error=("Invalid --label. Use 1 to 96 ASCII letters, digits, spaces, "
                                "parentheses, slashes, dots, underscores or hyphens, start with "
                                "a letter or digit, and use no leading or trailing whitespace.\n"))
        self.spawn.assert_not_called()

    def test_grant_and_percentage_rounding(self):
        for text, mode, expected in (
            ("$0.00", AMOUNT, 0), ("$500", AMOUNT, 10000),
            ("$1,234.56", ["--limit-cents", "200000"], 6172),
            ("$1000000000000", ["--limit-cents", str(10**14)], 10000),
            ("$1,000,000,000,000.00", ["--limit-cents", str(10**14)], 10000),
            ("21.005% used", ["--percent-used"], 7899),
            ("21.005% remaining", ["--percent-remaining"], 2100),
            ("100%", ["--percent-used"], 0), ("0%", ["--percent-used"], 10000),
        ):
            self.read.return_value = (text + "\n").encode()
            self.observe(mode, expected)

    def test_split_pipe_output_is_reassembled(self):
        self.read.side_effect = [b"$12", b".34\n", b""]
        self.observe(expected=246)

    def test_unfinished_pipe_output_is_reported_as_a_timeout(self):
        reader = self.mock("visible.threading.Thread").return_value
        reader.is_alive.return_value = True
        with self.assertRaises(subprocess.TimeoutExpired) as caught:
            visible.read_visible("chrome", URL, PRIVATE)
        self.assertEqual(caught.exception.timeout, 5)
        self.assertNotIn(PRIVATE, str(caught.exception))
        self.assertNotIn(PRIVATE, repr(caught.exception))
        timeout = reader.join.call_args.args[0]
        self.assertGreaterEqual(timeout, 0)
        self.assertLessEqual(timeout, 5)

    def test_invalid_reset_time_says_to_use_unix_seconds(self):
        for reset in ("tomorrow", "2027-01-01", str(RESET) + ".0"):
            self.args[9] = reset
            self.observe(error=("Invalid --reset-at. Use a future Unix timestamp in seconds "
                                "and retry.\n"))
        self.spawn.assert_not_called()

    def test_expired_reset_time_says_to_set_a_future_time(self):
        self.args[9] = str(NOW)
        self.observe(error=EXPIRED_RESET)
        self.spawn.assert_not_called()

    def test_out_of_range_reset_time_says_to_use_unix_seconds(self):
        self.args[9] = str(RESET * 1000)
        self.observe(error="The reset time is out of range. Set --reset-at to a future Unix "
                           "timestamp in seconds and retry.\n")
        self.spawn.assert_not_called()

    def test_non_macos_platform_reports_unsupported_os(self):
        self.mock("visible.sys.platform", "linux")
        self.observe(error="Reading the browser directly is only supported on macOS.\n")
        self.spawn.assert_not_called()

    def test_balance_above_limit_says_to_check_the_grant(self):
        self.read.return_value = b"$500.01\n"
        self.observe(error=("The visible balance exceeds --limit-cents. Check the account and "
                            "label, verify the original grant amount in cents, and retry.\n"))

    def test_percentage_above_100_is_reported_before_a_flag_mismatch(self):
        for flag in ("--percent-used", "--percent-remaining"):
            for result in (b"101%\n", b"101% remaining\n", b"100.000000001% used\n"):
                self.read.return_value = result
                self.observe([flag], error=(
                    "The visible percentage exceeds 100%. Check the account and "
                    "label, reload the page, and retry.\n"))

    def test_percentage_mismatch_names_the_matching_option(self):
        for shown, selected in (("remaining", "used"), ("used", "remaining")):
            self.read.return_value = f"30% {shown}\n".encode()
            self.observe([f"--percent-{selected}"], error=(
                f"The visible percentage is marked '{shown}'. Check the label and "
                f"retry with --percent-{shown}.\n"))

    def test_ambiguous_missing_private_or_invalid_output(self):
        # The automation returns empty for missing focus, changed URL,
        # mismatched labels and multiple visible matches.
        for result in (b"", b"\n", b"$1\n$2\n", b"$10.99 $20.00\n", b"$1.25",
                       b"$1,2.0\n", b"-$12\n", b"$1.999\n",
                       b"$1\xff\n", PRIVATE.encode() * 8 + b"\n"):
            self.read.return_value = result
            self.observe()
        self.read.return_value = b"-0.5%\n"
        self.observe(["--percent-used"])

    def test_amount_of_the_other_kind_names_the_option_to_use(self):
        self.read.return_value = b"$45\n"
        for flag in ("--percent-used", "--percent-remaining"):
            self.observe([flag], error=(
                "The visible amount is in dollars. Check the label and retry with "
                "--limit-cents instead of a percentage option.\n"))
        for result in (b"9%\n", b"9% used\n", b"9% remaining\n"):
            self.read.return_value = result
            self.observe(error=(
                "The visible amount is a percentage. Check the label and retry with "
                "--percent-used or --percent-remaining instead of --limit-cents.\n"))
        for result in (b"-0.5%\n", b"foo%bar\n"):
            self.read.return_value = result
            self.observe()
        for result in (b"$10.99 $20.00\n", b"$1.999\n"):
            self.read.return_value = result
            for flag in ("--percent-used", "--percent-remaining"):
                self.observe([flag])

    def test_timeout_failure_and_expired_sample(self):
        self.child.wait.side_effect = subprocess.TimeoutExpired(PRIVATE, 5)
        self.observe(error=TIMED_OUT)
        self.child.kill.assert_called_once()
        self.child.wait.side_effect = None
        self.child.wait.return_value = 1
        self.observe(error=READ_FAILED)
        self.child.wait.return_value = 0
        self.clock.side_effect = [NOW, RESET]
        self.observe(error=EXPIRED_RESET)

    def test_clock_order_within_one_second(self):
        self.clock.side_effect = [NOW + 0.25, NOW + 0.75]
        self.observe(expected=246)
        self.clock.side_effect = [NOW + 0.75, NOW + 0.25]
        self.observe(error=("The system clock moved backward during the browser read. "
                            "Check the system clock and retry.\n"))

    def test_backward_clock_during_a_read_says_to_check_the_clock(self):
        self.clock.side_effect = [NOW, NOW - 1]
        self.observe(error=("The system clock moved backward during the browser read. "
                            "Check the system clock and retry.\n"))

    def test_failed_read_names_the_page_and_permissions_to_check(self):
        self.child.wait.return_value = 1
        self.observe(error=READ_FAILED)
        # A read that worked but matched nothing is not a permission problem.
        self.child.wait.return_value = 0
        self.read.return_value = b"\n"
        self.observe()

    def test_no_observation_names_the_page_label_focus_and_retry(self):
        self.read.return_value = b"\n"
        self.observe(error=("No visible amount matched the case-sensitive label exactly once. "
                            "Open the exact page given by --url in the front tab, keep the "
                            "browser window frontmost with that tab focused, check the exact "
                            "label given by --label, and retry.\n"))

    def test_no_observation_asks_for_a_frontmost_browser_window(self):
        # A focused tab in a background browser window still produces no observation,
        # because the automation requires the browser itself to be frontmost.
        self.read.return_value = b"\n"
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            code = visible.main(self.args + AMOUNT)
        self.assertEqual(code, 1)
        self.assertEqual(out.getvalue(), "")
        self.assertIn("browser window frontmost", err.getvalue())

    def test_missing_osascript_names_the_executable(self):
        self.spawn.side_effect = FileNotFoundError(2, PRIVATE, "/usr/bin/osascript")
        message = "/usr/bin/osascript was not found. Check your macOS installation and retry."
        self.observe(error=message + "\n")
        for read, args in ((visible.read_visible, ("chrome", URL, LABEL)),
                           (visible.capture_dashboard, ("safari", "claude"))):
            with self.assertRaises(ValueError) as caught:
                read(*args)
            self.assertEqual(str(caught.exception), message)
            self.assertIsNone(caught.exception.__context__)

    def test_osascript_launch_error_reports_browser_read_failure(self):
        self.spawn.side_effect = OSError("missing")
        self.observe(error=READ_FAILED)
        with self.assertRaisesRegex(
                ValueError,
                "^The browser read failed\\. Open the usage dashboard in the front tab, "
                "allow Automation and JavaScript from Apple Events, and retry\\.$"):
            visible.capture_dashboard("safari", "claude")

    def test_non_ascii_rows_within_the_utf16_limit_are_read(self):
        rows = [["😀" * 138 + str(i), "Active", "$4 / $10", "Feb 1, 2031"]
                for i in range(20)]
        text = json.dumps(rows, ensure_ascii=False, separators=(",", ":"))
        self.assertLessEqual(len(text.encode("utf-16-le")) // 2, 8192)
        self.assertGreater(len(text.encode()), 8192)
        self.read.return_value = (text + "\n").encode()
        self.assertEqual(visible.capture_dashboard("safari", "openai"), rows)

    def test_dashboard_pipe_is_drained_before_osascript_exits(self):
        rows = [["😀" * 138 + str(i), "Active", "$4 / $10", "Feb 1, 2031"]
                for i in range(20)]
        text = json.dumps(rows, ensure_ascii=False, separators=(",", ":"))
        stream = [(text + "\n").encode()]
        started = threading.Event()

        def read(fd, count):
            started.set()
            data, stream[0] = stream[0][:count], stream[0][count:]
            return data

        def wait(timeout):
            if not started.wait(0.2):
                raise subprocess.TimeoutExpired("osascript", timeout)
            return 0

        self.read.side_effect = read
        self.child.wait.side_effect = wait
        self.assertEqual(visible.capture_dashboard("safari", "openai"), rows)

    def test_dashboard_shapes_and_scoped_programs(self):
        examples = {
            "anthropic": [["Sample", "$0.08", "Test", "Jan 1, 2032", "Jan 1, 2031"]],
            "openai": [["Jan 1, 2031", "Active", "$0.07 / $0.15", "Jan 1, 2032"]],
            "claude": [["This week", "13% used", "Resets Saturday 4:15 AM"]],
        }
        for source, rows in examples.items():
            self.read.return_value = (json.dumps(rows) + "\n").encode()
            self.assertEqual(visible.capture_dashboard("safari", source), rows)
            args = self.spawn.call_args.args[0]
            self.assertEqual(args[-2:], ["safari", visible._PROFILES[source][0]])
            program = args[4]
            self.assertNotIn("document.body", program)
            self.assertNotIn("querySelectorAll('button", program)
            self.assertEqual("aria-valuetext" in program, source == "claude")
            self.assertEqual("tBodies" in program, source != "claude")
        self.assertNotIn(visible._PROFILES["claude"][0], visible.PAGES)

    def test_blank_balance_rejects_the_whole_grant_table(self):
        for source, rows in (
            ("openai", [["Jan 1, 2031", "Active", "$4 / $10", "Feb 1, 2031"],
                        ["Jan 2, 2031", "Active", "", "Feb 2, 2031"]]),
            ("anthropic", [["Sample", "   ", "Test", "Jan 1, 2032", "Jan 1, 2031"]]),
        ):
            self.read.return_value = (json.dumps(rows) + "\n").encode()
            with self.assertRaises(ValueError) as caught:
                visible.capture_dashboard("safari", source)
            self.assertEqual(str(caught.exception),
                             "A grant balance is blank. Wait for the usage dashboard "
                             "to finish loading and retry.")

    def test_openai_grant_balances_are_dollars_within_their_total(self):
        rows = [["Jan 1, 2031", "Active", "$4 / $10", "Feb 1, 2031"]]
        self.read.return_value = (json.dumps(rows) + "\n").encode()
        self.assertEqual(visible.capture_dashboard("safari", "openai"), rows)
        rows[0][2] = "$0.19"
        self.read.return_value = (json.dumps(rows) + "\n").encode()
        self.assertEqual(visible.capture_dashboard("safari", "openai"), rows)
        rows[0][2] = "$1,000,000,000,000.00"
        self.read.return_value = (json.dumps(rows) + "\n").encode()
        self.assertEqual(visible.capture_dashboard("safari", "openai"), rows)
        for balance in ("$15 / $3.48", "$0 / $0", "$0.00 / $0.00",
                        "$05 / $15", "$3.48 / $015", "not dollars"):
            rows[0][2] = balance
            self.read.return_value = (json.dumps(rows) + "\n").encode()
            with self.assertRaises(ValueError) as caught:
                visible.capture_dashboard("safari", "openai")
            self.assertEqual(str(caught.exception),
                             "No matching visible usage dashboard. Open the usage dashboard "
                             "in the front tab, check the account, wait for it to finish loading, "
                             "and retry.")

    def test_anthropic_grant_balances_are_dollars_within_their_total(self):
        rows = [["Sample", "$0.08", "Test", "Jan 1, 2032", "Jan 1, 2031"]]
        self.read.return_value = (json.dumps(rows) + "\n").encode()
        self.assertEqual(visible.capture_dashboard("safari", "anthropic"), rows)
        rows[0][1] = "$4 / $10"
        self.read.return_value = (json.dumps(rows) + "\n").encode()
        self.assertEqual(visible.capture_dashboard("safari", "anthropic"), rows)
        for balance in ("$15 / $3.48", "$0 / $0", "$0.00 / $0.00",
                        "$05", "not dollars"):
            rows[0][1] = balance
            self.read.return_value = (json.dumps(rows) + "\n").encode()
            with self.assertRaises(ValueError) as caught:
                visible.capture_dashboard("safari", "anthropic")
            self.assertEqual(str(caught.exception),
                             "No matching visible usage dashboard. Open the usage dashboard "
                             "in the front tab, check the account, wait for it to finish loading, "
                             "and retry.")

    def test_organization_is_data_and_never_part_of_the_program(self):
        rows = [["Jan 1, 2031", "Active", "$0.19", "Jan 1, 2032"]]
        self.read.return_value = (json.dumps(rows) + "\n").encode()
        for account in ("Sample   Org", "-e Another Org"):
            self.assertEqual(visible.capture_dashboard("chrome", "openai", account), rows)
        first, second = self.spawn.call_args_list
        self.assertEqual(first.args[0], second.args[0])
        self.assertEqual(first.args[0][-1], "stdin")
        self.assertEqual(first.args[0][-4:-1], ["--", "chrome", visible._PROFILES["openai"][0]])
        self.assertTrue(all("Sample Org" not in word for word in first.args[0]))
        self.assertTrue(all("Another Org" not in word for word in first.args[0]))
        self.assertIn("querySelectorAll('button", first.args[0][4])
        self.assertEqual([call.args[0] for call in self.child.stdin.write.call_args_list],
                         [b'["Sample Org"]\n', b'["-e Another Org"]\n'])

    def test_dashboard_rejects_unknown_scopes_before_reading(self):
        cases = (
            ("firefox", "claude", None, "^Unsupported browser\\. Use 'chrome' or 'safari'\\.$"),
            ("chrome", "unknown", None,
             "^Unsupported dashboard source\\. Use one of: anthropic, claude, openai\\.$"),
            ("chrome", URL, None,
             "^Unsupported dashboard source\\. Use one of: anthropic, claude, openai\\.$"),
            ("chrome", "claude", "Sample",
             "^Account matching is not supported for claude\\. Omit account and retry\\.$"),
            ("chrome", "openai", "Sample Org\n" + PRIVATE,
             "^Invalid account name\\. Pass 1 to 128 printable characters\\.$"),
            ("chrome", "openai", "  ",
             "^Invalid account name\\. Pass 1 to 128 printable characters\\.$"),
            ("chrome", "anthropic", "x" * 129,
             "^Invalid account name\\. Pass 1 to 128 printable characters\\.$"),
        )
        for browser, source, account, pattern in cases:
            with self.assertRaisesRegex(ValueError, pattern):
                visible.capture_dashboard(browser, source, account)
        self.spawn.assert_not_called()

    def test_truncated_dashboard_json_keeps_the_reply_private(self):
        self.read.return_value = f'[["{PRIVATE}"\n'.encode()
        with self.assertRaises(ValueError) as caught:
            visible.capture_dashboard("safari", "claude")
        self.assertEqual(str(caught.exception),
                         "The browser returned invalid JSON. Reload the usage dashboard and retry.")
        self.assertIsNone(caught.exception.__context__)

    def test_dashboard_missing_or_malformed_data_is_private(self):
        for raw in (b"\n", b"[]\n", b"[[1,2,3]]\n", b'[["This week","0%"]]\n',
                    b'[["Other","0%","Resets later"]]\n', b'[["Fable","0%","?"]]\n',
                    b'[["Fable","0%","Resets "]]\n', b'[["Fable","0%","Resets   "]]\n',
                    b'[["Fable","0%","Resets soon"]]\n\n',
                    PRIVATE.encode() * 500 + b"\n", b'[["PRIVATE_BROWSER_DATA"]]\n',
                    b'[["This week","PRIVATE_BROWSER_DATA","Resets later"]]\n',
                    b'[["This week","101% used","Resets later"]]\n',
                    b'[["This week","100.5%","Resets later"]]\n',
                    b'[["This week","05% used","Resets later"]]\n',
                    b'[["Fable","$3.48 USD used","Resets later"]]\n',
                    b'[["Fable","$3.4 / $15 USD used","Resets later"]]\n',
                    b'[["Fable","$05 / $15 USD used","Resets later"]]\n',
                    b'[["Fable","$3.48 / $015 USD used","Resets later"]]\n',
                    b'[["Fable","$3.48 / $15 EUR used","Resets later"]]\n',
                    b'[["Fable","$15 / $3.48 USD used","Resets later"]]\n',
                    b'[["Fable","$0 / $0 USD used","Resets later"]]\n',
                    b'[["Fable","$0.00 / $0.00 USD used","Resets later"]]\n'):
            self.read.return_value = raw
            with self.assertRaisesRegex(
                    ValueError,
                    "^No matching visible usage dashboard\\. Open the usage dashboard "
                    "in the front tab, check the account, wait for it to finish loading, "
                    "and retry\\.$"):
                visible.capture_dashboard("safari", "claude")

    def test_a_credit_in_dollars_is_read_beside_the_week(self):
        rows = [["This week", "41% used", "Resets Fri 6:00 PM"],
                ["Claude Duet credit", "$3.48 / $15 USD used", "Resets Fri 6:00 PM"],
                ["24-hour limit", "$0 / $1,000 USD used", "Resets at 9:08 AM"]]
        self.read.return_value = (json.dumps(rows) + "\n").encode()
        self.assertEqual(visible.capture_dashboard("safari", "claude"), rows)

    def test_repeated_claude_meter_names_are_not_evidence(self):
        rows = [["This week", "38% used", "Resets Monday 3:30 PM"],
                ["This week", "39% used", "Resets Tuesday 3:30 PM"]]
        self.read.return_value = (json.dumps(rows) + "\n").encode()
        with self.assertRaisesRegex(
                ValueError,
                "^No matching visible usage dashboard\\. Open the usage dashboard "
                "in the front tab, check the account, wait for it to finish loading, "
                "and retry\\.$"):
            visible.capture_dashboard("safari", "claude")

    def test_dashboard_without_a_match_says_how_to_retry(self):
        self.read.return_value = b"\n"
        with self.assertRaisesRegex(
                ValueError,
                "^No matching visible usage dashboard\\. Open the usage dashboard "
                "in the front tab, check the account, wait for it to finish loading, "
                "and retry\\.$"):
            visible.capture_dashboard("safari", "claude")

    def test_dashboard_reports_timeout_read_failure_and_unsupported_os(self):
        self.child.wait.side_effect = subprocess.TimeoutExpired(PRIVATE, 5)
        with self.assertRaisesRegex(ValueError, "^" + TIMED_OUT.strip() + "$"):
            visible.capture_dashboard("safari", "claude")
        self.child.wait.side_effect = None
        self.child.wait.return_value = 1
        with self.assertRaisesRegex(
                ValueError,
                "^The browser read failed\\. Open the usage dashboard in the front tab, "
                "allow Automation and JavaScript from Apple Events, and retry\\.$"):
            visible.capture_dashboard("safari", "claude")
        self.mock("visible.sys.platform", "linux")
        with self.assertRaisesRegex(
                ValueError, "^Reading the browser directly is only supported on macOS\\.$"):
            visible.capture_dashboard("safari", "claude")


if __name__ == "__main__":
    unittest.main()
