"""Offline synthetic readings only. Never invoke osascript or a browser."""

from contextlib import redirect_stderr, redirect_stdout
import io
import json
import os
import shutil
import subprocess
import sys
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
                  "Open the exact page given by --url in the front tab, keep that tab "
                  "focused, check the exact label given by --label, and retry.\n")
INVALID_OPTIONS = ("The options are invalid, so the browser was not read. Run this program "
                   "with --help, correct them, and retry.\n")
INVALID_URL = ("Unsupported URL. Use an exact URL listed by --help "
               "and retry.\n")
EXPIRED_RESET = ("The reset time has passed. Set --reset-at to a future Unix "
                 "timestamp and retry.\n")
READ_FAILED = ("The browser read failed. Open the --url page in the front tab, allow "
               "Automation and JavaScript from Apple Events, and retry.\n")
TIMED_OUT = ("The browser did not answer in time. Check for a macOS permission "
             "prompt or a hung browser and retry.\n")


@unittest.skipUnless(shutil.which("node"), "Node runs the isolated DOM fixture")
class FocusedTables(unittest.TestCase):
    def node(self, harness, body):
        # A real range measures the node it selected, not the walker's last one.
        harness = harness.replace("selectNodeContents:()=>null, getClientRects:()=>current.rects",
                                  "selectNodeContents:n=>{ current = n; }, getClientRects:()=>current.rects")
        run = subprocess.run([shutil.which("node"), "-"], input=harness.replace("BODY", body).encode(),
                             capture_output=True, timeout=5)
        self.assertEqual(run.returncode, 0, run.stderr)

    def test_duplicate_labels_stop_matching_after_the_second(self):
        harness = r"""
function project(duplicate) {
    let reads = 0;
    const label = "Grant";
    const data = Array.from({length:20}, (_, i) => {
        const row = ["", "$5"];
        Object.defineProperty(row, 0, {get() { reads++; return duplicate || i === 0 ? label : "Other"; }});
        return row;
    });
    const result = (() => { BODY })();
    return {reads, result};
}
const duplicate = project(true);
if (duplicate.result !== "" || duplicate.reads !== 2) process.exit(1);
const unique = project(false);
if (unique.result !== "$5" || unique.reads !== 20) process.exit(2);
"""
        self.node(harness, visible._MATCH)

    def test_duplicate_accounts_stop_after_the_second_match(self):
        harness = r"""
function project(duplicate) {
    let reads = 0;
    const argv = ['safari', 'page', 'Org'], label = 'Org';
    const accounts = Array.from({length:20}, () => 'Other');
    for (let i = 0; i < accounts.length; i++)
        Object.defineProperty(accounts, i, {get() {
            reads++;
            return duplicate || i === 0 ? label : 'Other';
        }});
    const data = {rows:[['ok']], accounts};
    const result = (() => { BODY })();
    return {reads, result};
}
const duplicate = project(true);
if (duplicate.result !== '' || duplicate.reads !== 2) process.exit(1);
const unique = project(false);
if (unique.result !== '[["ok"]]' || unique.reads !== 20) process.exit(2);
"""
        self.node(harness, visible._ROWS)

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
// 21 shared ancestors, 28 visible parents, and three checks in the faded branch.
if (styles !== 52) process.exit(2);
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

    def test_known_hidden_text_is_not_measured_again(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture(style) {
    let reads = 0, next = 0;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    const parent = {parentElement:root, style, closest:()=>null};
    const rect = {left:0, top:0, right:10, bottom:10, width:10, height:10};
    const nodes = [];
    for (let i = 0; i < 20; i++) {
        const data = "Grant " + i + ": $" + i;
        nodes.push({data, length:data.length, parentElement:parent});
    }
    const getComputedStyle = el => Object.assign(
        {visibility:"visible", opacity:"1", color:"black"}, el.style);
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null,
            getClientRects:()=>{ reads++; return [rect]; }})};
    const result = BODY;
    return {reads, result};
}
for (const style of [{opacity:"0"}, {visibility:"hidden"}, {color:"rgba(0, 0, 0, 0)"}]) {
    const {reads, result} = capture(style);
    if (result !== "[]") process.exit(1);
    if (reads !== 1) process.exit(2);
}
"""
        self.node(harness, body)

    def test_known_hidden_amounts_do_not_measure_their_labels(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture() {
    let reads = 0, next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, opacity:"1", closest:()=>null};
    const faded = {parentElement:root, opacity:"0", closest:()=>null};
    const rect = {left:0, top:0, right:90, bottom:16, width:90, height:16};
    const node = (data, parentElement) => ({data, length:data.length, parentElement});
    const nodes = [];
    for (let i = 0; i < 20; i++) nodes.push(node("Grant " + i, root), node("$" + i, faded));
    nodes.push(node("Promotional credits", root), node("$5", root));
    const getComputedStyle = el => ({visibility:"visible", opacity:el.opacity, color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null,
            getClientRects:()=>{ reads++; return [rect]; }}),
        elementFromPoint:()=>current.parentElement};
    const result = BODY;
    return {reads, result};
}
const {reads, result} = capture();
if (result !== '[["Promotional credits","$5"]]') process.exit(1);
// The first hidden pair, 19 hidden amounts, and the visible pair.
if (reads !== 23) process.exit(2);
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
function capture(inert, busy = "", embedded = false) {
    let next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    const parent = {parentElement:root, closest:s => {
        const busySelector = /\[aria-busy="true"( i)?\]/.exec(s);
        return (inert && s.includes("[inert]")) ||
            (busy && busySelector && (busySelector[1] || busy === "true")) ||
            (embedded && s.split(",").includes(embedded)) ? {} : null;
    }};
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
if (capture(false, "true") !== "[]") process.exit(3);
if (capture(false, "TRUE") !== "[]") process.exit(5);
for (const tag of ["iframe", "object", "embed", '[role="button"]'])
    if (capture(false, false, tag) !== "[]") process.exit(4);
"""
        self.node(harness, body)

    def test_aria_hidden_is_honored_in_any_letter_case(self):
        line = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        dashboard = visible._DASHBOARD.replace("EXPECTED_URL", '"page"').replace(
            "COLLECT_ROWS", "for (const cell of cells) if (visible(cell)) rows.push([text(cell)]);")
        harness = r"""
function capture(hidden) {
    let next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const rect = {left:0, top:0, right:90, bottom:16, width:90, height:16};
    const cell = {parentElement:null, innerText:"Grant",
        getBoundingClientRect:()=>rect, contains:()=>true,
        closest:s => {
            const found = /\[aria-hidden="true"( i)?\]/.exec(s);
            return found && (found[1] ? hidden.toLowerCase() : hidden) === "true" ? {} : null;
        }};
    const nodes = [{data:"Promotional credits: $5", length:23, parentElement:cell}];
    const cells = [cell];
    const getComputedStyle = () => ({visibility:"visible", display:"block", opacity:"1", color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:cell,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null, getClientRects:()=>[rect]}),
        elementFromPoint:()=>cell};
    const result = BODY;
    return result;
}
"""
        for body, read, empty in (
                (line, '[["Promotional credits","$5"]]', "[]"),
                (dashboard, '{"rows":[["Grant"]],"accounts":[]}', "")):
            checks = (f"if (capture('false') !== {json.dumps(read)}) process.exit(1);\n"
                      "for (const value of ['true', 'TRUE', 'True'])\n"
                      f"    if (capture(value) !== {json.dumps(empty)}) process.exit(2);\n")
            self.node(harness + checks, body)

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
if (capture({webkitTextFillColor:"color(display-p3 1 0 0 / 0)"}) !== "[]") process.exit(6);
if (capture({webkitTextFillColor:"color(display-p3 1 0 0 / 0.5)"}) !== read) process.exit(7);
if (capture({webkitTextFillColor:"color(display-p3 1 0 0 / 0.0)"}) !== "[]") process.exit(8);
if (capture({color:"rgba(0, 0, 0, 0.00)"}) !== "[]") process.exit(9);
"""
        self.node(harness, body)

    def test_opaque_child_under_transparent_ancestor_is_read(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture(order) {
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
    const getComputedStyle = el => ({visibility:"visible", opacity:"1", color:el.color});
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
function capture() {
    let styles = 0, next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const element = (parentElement, visibility) => ({parentElement, visibility, closest:()=>null});
    let root = element(null, "visible");
    for (let i = 0; i < 20; i++) root = element(root, "visible");
    const rect = {left:0, top:0, right:10, bottom:10, width:10, height:10};
    const nodes = [];
    for (let i = 0; i < 20; i++) {
        const data = "Grant " + i + ": $" + i;
        nodes.push({data, length:data.length, parentElement:element(root, "hidden")});
    }
    const getComputedStyle = el => {
        styles++;
        return {visibility:el.visibility, opacity:"1", color:"black"};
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
if (styles !== 20) process.exit(2);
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

    def test_misaligned_amounts_skip_hit_testing(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture() {
    let hits = 0, next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    const nodes = [];
    for (let i = 0; i < 20; i++) {
        const label = "Paid credits " + i, amount = "$" + (i + 1);
        nodes.push({data:label, length:label.length, parentElement:root,
            rects:[{left:0, top:0, right:40, bottom:16, width:40, height:16}]});
        nodes.push({data:amount, length:amount.length, parentElement:root,
            rects:[{left:50, top:20, right:90, bottom:36, width:40, height:16}]});
    }
    for (const [data, left, top] of [["Promotional credits", 0, 50], ["$5", 0, 70]])
        nodes.push({data, length:data.length, parentElement:root,
            rects:[{left, top, right:left + 40, bottom:top + 16, width:40, height:16}]});
    const getComputedStyle = () => ({visibility:"visible", opacity:"1", color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null, getClientRects:()=>current.rects}),
        elementFromPoint:()=>{ hits++; return root; }};
    const result = BODY;
    return {hits, result};
}
const {hits, result} = capture();
if (result !== '[["Promotional credits","$5"]]') process.exit(1);
if (hits !== 2) process.exit(2);
"""
        self.node(harness, body)

    def test_misaligned_amounts_skip_style_checks(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture() {
    let strays = 0, next = 0;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    let current = null;
    const node = (data, left, y, parentElement) => ({data, length:data.length, parentElement,
        rects:[{left, top:y, right:left + 40, bottom:y + 16, width:40, height:16}]});
    const nodes = [];
    for (let i = 0; i < 20; i++) {
        nodes.push(node("Paid credits " + i, 0, 0, root));
        nodes.push(node("$" + (i + 1), 50, 20, {parentElement:root, stray:true, closest:()=>null}));
    }
    nodes.push(node("Promotional credits", 0, 50, root), node("$5", 0, 70, root));
    const getComputedStyle = el => {
        if (el.stray) strays++;
        return {visibility:"visible", opacity:"1", color:"black"};
    };
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null, getClientRects:()=>current.rects}),
        elementFromPoint:()=>root};
    const result = BODY;
    return {strays, result};
}
const {strays, result} = capture();
if (result !== '[["Promotional credits","$5"]]') process.exit(1);
if (strays !== 0) process.exit(2);
"""
        self.node(harness, body)

    def test_irrelevant_text_is_not_measured(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture(texts) {
    let reads = 0, probes = 0, next = 0, current = null;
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
    const original = String.prototype.includes;
    String.prototype.includes = function(search) {
        if (search === "$" || search === "%") probes++;
        return original.call(this, search);
    };
    const result = BODY;
    String.prototype.includes = original;
    return {reads, probes, result};
}
const other = Array(20).fill("Reset soon!");
const plain = capture([...other, "Promotional credits", "$5"]);
if (plain.result !== '[["Promotional credits","$5"]]') process.exit(1);
if (plain.reads !== 2) process.exit(2);
if (plain.probes !== 0) process.exit(5);
// The first other line after a label still separates it from the amount.
const split = capture(["Promotional credits", ...other, "$5"]);
if (split.result !== "[]") process.exit(3);
if (split.reads !== 2) process.exit(4);
"""
        self.node(harness, body)

    def test_labels_are_measured_only_when_an_amount_needs_one(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture() {
    let reads = 0, names = 0, next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    const rect = {left:0, top:0, right:90, bottom:16, width:90, height:16};
    const texts = Array.from({length:40}, (_, i) => "Grant " + i);
    const nodes = [...texts, "Promotional credits", "$5"].map(
        data => ({data, length:data.length, parentElement:root}));
    const getComputedStyle = () => ({visibility:"visible", opacity:"1", color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null,
            getClientRects:()=>{ reads++; return [rect]; }}),
        elementFromPoint:()=>root};
    const original = RegExp.prototype.test;
    RegExp.prototype.test = function(value) {
        if (this.source.startsWith('^[A-Za-z0-9]')) names++;
        return original.call(this, value);
    };
    const result = BODY;
    RegExp.prototype.test = original;
    return {reads, names, result};
}
const {reads, names, result} = capture();
if (result !== '[["Promotional credits","$5"]]') process.exit(1);
if (reads !== 2) process.exit(2);
if (names !== 1) process.exit(3);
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
function capture(items) {
    let reads = 0, next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    const excluded = {parentElement:root, closest:()=>({})};
    const rect = {left:0, top:0, right:90, bottom:16, width:90, height:16};
    const nodes = items.map(([data, skip]) => ({data, length:data.length, parentElement:skip ? excluded : root}));
    const getComputedStyle = () => ({visibility:"visible", opacity:"1", color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null,
            getClientRects:()=>{ reads++; return [rect]; }}),
        elementFromPoint:()=>current.parentElement};
    const result = BODY;
    return {reads, result};
}
const buttons = Array.from({length:20}, (_, i) => ["Button " + i, true]);
const plain = capture([...buttons, ["Promotional credits", false], ["$5", false]]);
if (plain.result !== '[["Promotional credits","$5"]]') process.exit(1);
if (plain.reads !== 2) process.exit(2);
// Visible text in an excluded container after a label still separates it from a later amount.
const split = capture([["Promotional credits", false], ["Button 0", true], ["$5", false]]);
if (split.result !== "[]") process.exit(3);
if (split.reads !== 2) process.exit(4);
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

    def test_overlong_text_is_not_scanned_for_amounts(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture() {
    let executions = 0, next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    const rect = {left:0, top:0, right:90, bottom:16, width:90, height:16};
    const nodes = [];
    for (let i = 0; i < 20; i++) {
        const data = "Reset soon! " + "x".repeat(160) + i;
        nodes.push({data, length:data.length, parentElement:root});
        const short = "Reset soon! " + i;
        nodes.push({data:short, length:short.length, parentElement:root});
    }
    for (const data of ["Promotional credits", "$5"])
        nodes.push({data, length:data.length, parentElement:root});
    const getComputedStyle = () => ({visibility:"visible", opacity:"1", color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null, getClientRects:()=>[rect]}),
        elementFromPoint:()=>current.parentElement};
    const original = RegExp.prototype.exec;
    RegExp.prototype.exec = function(value) {
        if (this.source.startsWith("^(?:(.+?)")) executions++;
        return original.call(this, value);
    };
    const result = BODY;
    RegExp.prototype.exec = original;
    return {executions, result};
}
const {executions, result} = capture();
if (result !== '[[\"Promotional credits\",\"$5\"]]') process.exit(1);
if (executions !== 1) process.exit(2);
"""
        self.node(harness, body)

    def test_label_text_is_stripped_once_for_each_text_node(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture() {
    let replacements = 0, next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    const rect = {left:0, top:0, right:90, bottom:16, width:90, height:16};
    const nodes = [];
    for (let i = 0; i < 20; i++) {
        const data = "Grant " + i;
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
const {replacements, result} = capture();
if (result !== "[]") process.exit(1);
if (replacements !== 20) process.exit(2);
"""
        self.node(harness, body)

    def test_source_whitespace_inside_a_line_reads_as_one_space(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture(...texts) {
    let next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    const rect = {left:0, top:0, right:90, bottom:16, width:90, height:16};
    const nodes = texts.map(data => ({data, length:data.length, parentElement:root}));
    const getComputedStyle = () => ({visibility:"visible", opacity:"1", color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null, getClientRects:()=>[rect]}),
        elementFromPoint:()=>current.parentElement};
    const result = BODY;
    return result;
}
const read = '[["Promotional credits","$5"]]';
if (capture("Promotional\n    credits: $5") !== read) process.exit(1);
if (capture("Promotional\u00a0credits", "$5") !== read) process.exit(2);
// A second copy must be counted, or the first passes for the only one.
if (JSON.parse(capture("Promotional credits: $5", "Promotional  credits: $9")).length !== 2) process.exit(3);
"""
        self.node(harness, body)

    def test_spaced_colon_label_on_its_own_line_is_trimmed(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture(label) {
    let next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    const nodes = [
        {data:label, length:label.length, rects:[{left:0, top:0, right:90, bottom:16, width:90, height:16}], parentElement:root},
        {data:"$5", length:2, rects:[{left:0, top:20, right:40, bottom:36, width:40, height:16}], parentElement:root},
    ];
    const getComputedStyle = () => ({visibility:"visible", opacity:"1", color:"black"});
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>current = nodes[next++]}),
        createRange:()=>({selectNodeContents:()=>null, getClientRects:()=>current.rects}),
        elementFromPoint:()=>root};
    const result = BODY;
    return result;
}
const read = '[["Promotional credits","$5"]]';
if (capture("Promotional credits:") !== read) process.exit(1);
if (capture("Promotional credits :") !== read) process.exit(2);
"""
        self.node(harness, body)

    def test_irrelevant_text_does_not_allocate_a_range(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture() {
    let ranges = 0, next = 0;
    const location = {href:"page"}, window = {}, top = window;
    const NodeFilter = {SHOW_TEXT:4};
    const root = {parentElement:null, closest:()=>null};
    const nodes = Array.from({length:20}, () => ({data:"Reset soon!", parentElement:root}));
    const document = {visibilityState:"visible", hasFocus:()=>true, body:root,
        createTreeWalker:()=>({nextNode:()=>nodes[next++]}),
        createRange:()=>{ ranges++; return {}; }};
    const result = BODY;
    return {ranges, result};
}
const {ranges, result} = capture();
if (result !== "[]") process.exit(1);
if (ranges !== 0) process.exit(2);
"""
        self.node(harness, body)

    def test_capture_reuses_one_range_across_text_nodes(self):
        body = visible._CAPTURE.replace("EXPECTED_URL", '"page"')
        harness = r"""
function capture() {
    let ranges = 0, names = 0, next = 0, current = null;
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
    const original = RegExp.prototype.test;
    RegExp.prototype.test = function(value) {
        if (this.source.startsWith('^[A-Za-z0-9]')) names++;
        return original.call(this, value);
    };
    const result = BODY;
    RegExp.prototype.test = original;
    return {ranges, names, count:JSON.parse(result).length};
}
const {ranges, names, count} = capture();
if (count !== 20) process.exit(1);
if (ranges !== 1) process.exit(2);
if (names !== 20) process.exit(3);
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
// 21 shared ancestors, 28 visible cells, and three checks in the faded branch.
if (styles !== 52) process.exit(2);
"""
        self.node(harness, body)

    def test_transparent_dashboard_text_is_not_read(self):
        body = visible._DASHBOARD.replace("EXPECTED_URL", '"page"').replace(
            "COLLECT_ROWS", "for (const cell of cells) if (visible(cell)) rows.push([text(cell)]);")
        harness = r"""
function capture(fill, left = 0) {
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100;
    const rect = {left, top:0, right:left + 90, bottom:16};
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
if (capture({}, -10) !== "") process.exit(4);
if (capture({}, 20) !== "") process.exit(5);
"""
        self.node(harness, body)

    def test_short_dashboard_cells_skip_character_array_copies(self):
        body = visible._DASHBOARD.replace("EXPECTED_URL", '"page"').replace(
            "COLLECT_ROWS", 'for (let i = 0; i < 20; i++) rows.push(["Grant " + i]);')
        harness = r"""
function capture() {
    let copies = 0;
    const location = {href:"page"}, window = {}, top = window;
    const document = {visibilityState:"visible", hasFocus:()=>true};
    const original = Array.from;
    Array.from = function(value) {
        if (typeof value === "string") copies++;
        return original.call(this, value);
    };
    try {
        const result = BODY;
        return {copies, rows:JSON.parse(result).rows};
    } finally {
        Array.from = original;
    }
}
const {copies, rows} = capture();
if (rows.length !== 20 || rows[19][0] !== "Grant 19") process.exit(1);
if (copies !== 0) process.exit(2);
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
function capture(...items) {
    let next = 0, current = null;
    const location = {href:"page"}, window = {}, top = window;
    const innerWidth = 100, innerHeight = 100, NodeFilter = {SHOW_TEXT:4};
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
if (capture(promo, ["$100", 0, 0]) !== "[]") process.exit(4);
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
        body = body.replace("ACCOUNT_CHECK", visible._BUTTONS)
        harness = r"""
const cell = value => ({value, colSpan:1, rowSpan:1, querySelector:()=>null});
const row = () => ({cells:["Jan 1, 2031","Active","$4 / $10","Feb 1, 2031"].map(cell),
    getAttribute:()=>null, querySelector:()=>null});
function project(change) {
    const visible = item => !item.hidden;
    const text = item => item.value;
    const rows=[], accounts=[], first=row(), second=row();
    const grantTable={
      tHead:{rows:[{cells:["Received","State","Balance","Expires"].map(cell)}]},
      tBodies:[{rows:[first,second]}], closest:()=>null, querySelector:()=>null, getAttribute:()=>null
    };
    const control={value:"Example",getAttribute:()=>null,querySelector:()=>null,closest:()=>null};
    const document={querySelectorAll:s=>s==="table"?[grantTable]:s.startsWith("button")?[control]:[]};
    change(grantTable,second,control);
    BODY
    return rows;
}
function hiddenCellText(...texts) {
    return (_, row) => {
        const cell = row.cells[1];
        const matches = s => s === '[aria-hidden="true" i]' ? texts.map(textContent => ({textContent})) : [];
        cell.value = ['Active', ...texts].join(' ');
        cell.querySelector = s => matches(s)[0] || null;
        cell.querySelectorAll = matches;
    };
}
if (project(()=>{}).length !== 2) process.exit(1);
if (project(hiddenCellText('')).length !== 2) process.exit(3);
if (project(hiddenCellText('', 'Private note')) !== "") process.exit(4);
for (const bad of [
  (_,r)=>r.hidden=true, (_,r)=>r.cells[1].hidden=true, (_,r)=>r.cells[2].rowSpan=2,
  t=>t.tHead.rows[0].cells[2].colSpan=2,
  t=>t.tFoot={rows:[row()]},
  (_,r)=>r.getAttribute=()=>"9", t=>t.getAttribute=()=>"7",
  t=>t.closest=s=>s.includes("aria-busy"), t=>t.closest=s=>s.includes("form"),
  t=>t.querySelector=s=>s.includes("form"), t=>t.querySelector=()=>true, (_,r,c)=>c.value="Next page",
  t=>t.querySelector=s=>s.split(",").includes("object"),
  t=>t.querySelector=s=>s.split(",").includes("embed"),
  (_,r,c)=>{ c.value="Load more"; c.closest=s=>s.includes("table"); },
  (_,r,c)=>c.value="Page 2",
  (_,r,c)=>c.value="Page 1 of 2",
  (_,r,c)=>{ c.value="Next page"; c.closest=s=>s.includes("form"); },
  (_,r,c)=>{ c.value=""; c.getAttribute=()=>" Next\n  page "; },
]) if (project(bad)!=="") process.exit(2);
"""
        self.node(harness, body)

    def test_paging_button_rejects_a_table_read_without_an_account(self):
        body = visible._TABLE.replace("HEADERS", '["Received","State","Balance","Expires"]')
        body = body.replace("ACCOUNT_CHECK", "")
        harness = r"""
function project(value, aria = null) {
    const cell = value => ({value, colSpan:1, rowSpan:1, querySelector:()=>null});
    const grantTable = {
        tHead:{rows:[{cells:["Received","State","Balance","Expires"].map(cell)}]},
        tBodies:[{rows:[{cells:["Jan 1, 2031","Active","$4 / $10","Feb 1, 2031"].map(cell),
            getAttribute:()=>null}]}],
        closest:()=>null, querySelector:()=>null, getAttribute:()=>null,
    };
    const button = {value, getAttribute:()=>aria};
    const visible = () => true, text = item => item.value, clean = s => (s || '').trim();
    const rows = [], accounts = [];
    const document = {querySelectorAll:s => s === "table" ? [grantTable] :
        s.includes("button") ? [button] : []};
    return (() => { BODY return "accepted"; })();
}
if (project("Buy credits") !== "accepted") process.exit(1);
if (project("Next page") !== "" || project("Load more") !== "") process.exit(2);
if (project("", "Next page") !== "") process.exit(3);
"""
        self.node(harness, body)

    def test_pagination_inputs_reject_incomplete_grant_tables(self):
        table = visible._TABLE.replace("HEADERS", '["Received","State","Balance","Expires"]')
        harness = r"""
function project(value) {
    const cell = value => ({value, colSpan:1, rowSpan:1, querySelector:()=>null});
    const grantTable = {
        tHead:{rows:[{cells:["Received","State","Balance","Expires"].map(cell)}]},
        tBodies:[{rows:[{cells:["Jan 1, 2031","Active","$4 / $10","Feb 1, 2031"].map(cell),
            getAttribute:()=>null, querySelector:()=>null}]}],
        closest:()=>null, querySelector:()=>null, getAttribute:()=>null,
    };
    const input = {tagName:"INPUT", type:"button", value, getAttribute:()=>null,
        querySelector:()=>null, closest:()=>null};
    const visible = () => true, clean = s => (s || '').trim().replace(/\s+/g, ' ');
    const text = item => item.tagName === "INPUT" ? undefined : item.value;
    const rows = [], accounts = [];
    const document = {querySelectorAll:s => s === "table" ? [grantTable] :
        s.includes('input[type="button"') ? [input] : []};
    return (() => { BODY return "accepted"; })();
}
if (project("Buy credits") !== "accepted") process.exit(1);
if (project("Next page") !== "") process.exit(2);
"""
        for account_check in ("", visible._BUTTONS):
            body = table.replace("ACCOUNT_CHECK", account_check)
            self.node(harness, body)

    def test_duplicate_tables_stop_after_the_second_match(self):
        body = visible._TABLE.replace("HEADERS", '["Received","State","Balance","Expires"]')
        body = body.replace("ACCOUNT_CHECK", "")
        harness = r"""
function project() {
    let checks = 0;
    const tables = Array.from({length:20}, () => ({
        tHead:{rows:[{cells:["Received", "State", "Balance", "Expires"].map(value =>
            ({value, colSpan:1, rowSpan:1}))}]}
    }));
    const visible = () => { checks++; return true; };
    const text = item => item.value, rows = [], accounts = [];
    const document = {querySelectorAll:() => tables};
    const result = (() => { BODY return "accepted"; })();
    return {checks, result};
}
const {checks, result} = project();
if (result !== "") process.exit(1);
// Four header cells and one table for each of the first two matches.
if (checks !== 10) process.exit(2);
"""
        self.node(harness, body)

    def test_non_matching_tables_skip_visibility_checks(self):
        body = visible._TABLE.replace("HEADERS", '["Received","State","Balance","Expires"]')
        body = body.replace("ACCOUNT_CHECK", "")
        harness = r"""
function project() {
    let checks = 0;
    const cell = value => ({value, colSpan:1, rowSpan:1, querySelector:()=>null});
    const makeTable = headers => ({
        tHead:{rows:[{cells:headers.map(cell)}]},
        tBodies:[{rows:[{cells:["Jan 1, 2031","Active","$4 / $10","Feb 1, 2031"].map(cell),
            getAttribute:()=>null, querySelector:()=>null}]}],
        closest:()=>null, querySelector:()=>null, getAttribute:()=>null
    });
    const visible = () => { checks++; return true; };
    const text = item => item.value;
    const rows = [], accounts = [], list = [];
    for (let i = 0; i < 20; i++) list.push(makeTable(["Received", "State", "Balance", "Notes"]));
    let reads = 0;
    const wide = makeTable(Array(100).fill("Extra"));
    const headers = wide.tHead.rows[0].cells;
    headers.forEach((header, i) => Object.defineProperty(headers, i, {
        get() { reads++; return header; }
    }));
    list.push(wide, makeTable(["Received", "State", "Balance", "Expires"]));
    const document = {querySelectorAll:s => s === "table" ? list : []};
    BODY
    return {checks, reads, count:rows.length};
}
const {checks, reads, count} = project();
if (count !== 1) process.exit(1);
// 4 header cells, 1 table, 1 body row, and 4 body cells for the matching table only.
if (checks !== 10) process.exit(2);
if (reads !== 0) process.exit(3);
"""
        self.node(harness, body)

    def test_oversized_table_without_rowcount_skips_body_visibility_checks(self):
        body = visible._TABLE.replace("HEADERS", '["Received","State","Balance","Expires"]')
        body = body.replace("ACCOUNT_CHECK", "")
        harness = r"""
function project() {
    let checks = 0;
    const cell = value => ({value, colSpan:1, rowSpan:1, querySelector:()=>null});
    const bodyRows = Array.from({length:40}, () => ({
        cells:["Jan 1, 2031","Active","$4 / $10","Feb 1, 2031"].map(cell),
        getAttribute:()=>null, querySelector:()=>null,
    }));
    const grantTable = {
        tHead:{rows:[{cells:["Received","State","Balance","Expires"].map(cell)}]},
        tBodies:[{rows:bodyRows.slice(0, 20)}, {rows:bodyRows.slice(20)}],
        closest:()=>null, querySelector:()=>null, getAttribute:()=>null,
    };
    const visible = () => { checks++; return true; };
    const text = item => item.value;
    const rows = [], accounts = [];
    const document = {querySelectorAll:s => s === "table" ? [grantTable] : []};
    const result = (() => { BODY return "accepted"; })();
    return {checks, result};
}
const {checks, result} = project();
if (result !== "") process.exit(1);
// Count all bodies before checking any body row or cell.
if (checks !== 5) process.exit(2);
"""
        self.node(harness, body)

    def test_oversized_table_rowcount_skips_body_visibility_checks(self):
        body = visible._TABLE.replace("HEADERS", '["Received","State","Balance","Expires"]')
        body = body.replace("ACCOUNT_CHECK", "")
        harness = r"""
function project() {
    let checks = 0;
    const cell = value => ({value, colSpan:1, rowSpan:1, querySelector:()=>null});
    const bodyRows = Array.from({length:40}, () => ({
        cells:["Jan 1, 2031","Active","$4 / $10","Feb 1, 2031"].map(cell),
        getAttribute:()=>null, querySelector:()=>null,
    }));
    const grantTable = {
        tHead:{rows:[{cells:["Received","State","Balance","Expires"].map(cell)}]},
        tBodies:[{rows:bodyRows}],
        closest:()=>null, querySelector:()=>null, getAttribute:() => "41",
    };
    const visible = () => { checks++; return true; };
    const text = item => item.value;
    const rows = [], accounts = [];
    const document = {querySelectorAll:s => s === "table" ? [grantTable] : []};
    const result = (() => { BODY return "accepted"; })();
    return {checks, result};
}
const {checks, result} = project();
if (result !== "") process.exit(1);
// 4 header cells and 1 table only; no body rows or cells are checked.
if (checks !== 5) process.exit(2);
"""
        self.node(harness, body)

    def test_partial_table_rowcount_skips_control_and_body_checks(self):
        body = visible._TABLE.replace("HEADERS", '["Received","State","Balance","Expires"]')
        body = body.replace("ACCOUNT_CHECK", "")
        harness = r"""
function project(total) {
    let checks = 0, scans = 0;
    const cell = value => ({value, colSpan:1, rowSpan:1, querySelector:()=>null});
    const bodyRows = Array.from({length:31}, () => ({
        cells:["Jan 1, 2031","Active","$4 / $10","Feb 1, 2031"].map(cell),
        getAttribute:()=>null, querySelector:()=>null,
    }));
    const grantTable = {
        tHead:{rows:[{cells:["Received","State","Balance","Expires"].map(cell)}]},
        tBodies:[{rows:bodyRows.slice(0, 20)}, {rows:bodyRows.slice(20)}],
        closest:()=>null, querySelector:()=>null, getAttribute:()=>total,
    };
    const visible = () => { checks++; return true; };
    const text = item => item.value;
    const rows = [], accounts = [];
    const document = {querySelectorAll:s => { scans++; return s === "table" ? [grantTable] : []; }};
    const result = (() => { BODY return "accepted"; })();
    return {checks, scans, result, count:rows.length};
}
const complete = project("32");
if (complete.result !== "accepted" || complete.count !== 31 || complete.checks !== 160) process.exit(1);
for (const total of ["33", "31", "-1"]) {
    const partial = project(total);
    if (partial.result !== "") process.exit(2);
    // 4 header cells and 1 table only; no control, body row or cell is checked.
    if (partial.checks !== 5 || partial.scans !== 1) process.exit(3);
}
"""
        self.node(harness, body)

    def test_account_buttons_share_the_pagination_scan(self):
        body = visible._TABLE.replace("HEADERS", '["Received","State","Balance","Expires"]')
        body = body.replace("ACCOUNT_CHECK", visible._BUTTONS)
        harness = r"""
function project() {
    let scans = 0;
    const cell = value => ({value, colSpan:1, rowSpan:1, querySelector:()=>null});
    const visible = () => true;
    const text = item => item.value;
    const rows = [], accounts = [];
    const grantTable = {
      tHead:{rows:[{cells:["Received","State","Balance","Expires"].map(cell)}]},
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

    def test_empty_account_aria_labels_skip_normalization(self):
        harness = r"""
function project(aria) {
    let replacements = 0;
    const buttons = Array.from({length:20}, (_, i) => ({value:"Org " + i,
        getAttribute:()=>aria, closest:()=>null, querySelector:()=>null}));
    const visible = () => true, text = b => b.value, accounts = [];
    const document = {querySelectorAll:()=>buttons};
    const original = String.prototype.replace;
    String.prototype.replace = function(search, replacement) {
        replacements++;
        return original.call(this, search, replacement);
    };
    try {
        const result = (() => { BODY return accounts; })();
        return {replacements, result};
    } finally {
        String.prototype.replace = original;
    }
}
const plain = project(null);
if (plain.result.length !== 20 || plain.result[19] !== "Org 19") process.exit(1);
if (plain.replacements !== 0) process.exit(2);
const paging = project(" Next\n  page ");
if (paging.result !== "" || paging.replacements !== 1) process.exit(3);
"""
        self.node(harness, visible._BUTTONS)

    def test_account_button_aria_labels_are_read_once(self):
        harness = r"""
function project() {
    let reads = 0;
    const buttons = Array.from({length:20}, (_, i) => ({value:"Org " + i,
        getAttribute:name => {
            if (name === "aria-label") reads++;
            return null;
        },
        closest:()=>null, querySelector:()=>null}));
    const visible = () => true, text = b => b.value, accounts = [];
    const document = {querySelectorAll:() => buttons};
    BODY
    return {reads, accounts};
}
const {reads, accounts} = project();
if (accounts.length !== 20 || accounts[19] !== "Org 19") process.exit(1);
if (reads !== 20) process.exit(2);
"""
        self.node(harness, visible._BUTTONS)

    def test_account_control_names_are_checked_for_paging_once(self):
        harness = r"""
function project(tagName) {
    let checks = 0;
    const controls = Array.from({length:20}, (_, i) => ({value:"Org " + i, tagName, type:"button",
        getAttribute:()=>null, querySelector:()=>null, closest:()=>null}));
    const visible = () => true, text = b => b.value, accounts = [];
    const document = {querySelectorAll:()=>controls};
    const original = RegExp.prototype.test;
    RegExp.prototype.test = function(value) {
        if (this.source.startsWith('^(?:(?:go to )?')) checks++;
        return original.call(this, value);
    };
    try {
        BODY
        return {checks, accounts};
    } finally {
        RegExp.prototype.test = original;
    }
}
for (const tag of ["INPUT", "BUTTON"]) {
    const {checks, accounts} = project(tag);
    if (accounts.length !== 20 || accounts[19] !== "Org 19") process.exit(1);
    // One check of the name and one of the aria-label for each control.
    if (checks !== 40) process.exit(2);
}
"""
        self.node(harness, visible._BUTTONS)

    def test_account_controls_do_not_need_a_separate_pagination_pass(self):
        harness = r"""
function project() {
    let scans = 0, reads = 0;
    const controls = Array.from({length:20}, (_, i) => ({value:"Org " + i,
        getAttribute:()=>null, querySelector:()=>null, closest:()=>null}));
    const some = Array.prototype.some;
    Array.prototype.some = function(test) {
        // Array.from copies the controls; identify the copy by its elements.
        if (this.length === controls.length && this[0] === controls[0])
            return some.call(this, (control, index, array) => {
                scans++;
                return test(control, index, array);
            });
        return some.call(this, test);
    };
    const visible = () => true, text = b => { reads++; return b.value; }, accounts = [];
    const document = {querySelectorAll:()=>controls};
    try {
        BODY
        return {scans, reads, accounts};
    } finally {
        Array.prototype.some = some;
    }
}
const {scans, reads, accounts} = project();
if (accounts.length !== 20 || accounts[19] !== "Org 19") process.exit(1);
if (reads !== 20 || scans !== 0) process.exit(2);
"""
        self.node(harness, visible._BUTTONS)

    def test_ordinary_links_cannot_name_the_selected_account(self):
        harness = r"""
function project(selected, links) {
    const control = (value, tagName) => ({value, tagName, getAttribute:()=>null,
        querySelector:()=>null, closest:()=>null});
    const controls = [control(selected, 'BUTTON'), ...links.map(v => control(v, 'A'))];
    const visible = () => true, text = b => b.value, accounts = [];
    const document = {querySelectorAll:()=>controls};
    const argv = ['safari', 'page', 'Selected Org'], label = argv[2];
    BODY
}
if (project('Another Org', ['Selected Org']) !== '') process.exit(1);
if (project('Selected Org', ['Selected Org']) !== '[["ok"]]') process.exit(2);
if (project('Selected Org', Array(65).fill('Other')) !== '[["ok"]]') process.exit(3);
"""
        self.node(harness, visible._BUTTONS + '\nconst data = {rows:[["ok"]], accounts};\n' + visible._ROWS)

    def test_links_with_a_button_role_count_as_account_buttons(self):
        harness = r"""
const control = (value, tagName, role = null) => ({value, tagName,
    getAttribute:name => name === 'role' ? role : null,
    querySelector:()=>null, closest:()=>null});
function project(...controls) {
    const visible = () => true, text = b => b.value, accounts = [];
    const document = {querySelectorAll:()=>controls};
    const argv = ['safari', 'page', 'Selected Org'], label = argv[2];
    BODY
}
const link = control('Selected Org', 'A', 'button');
if (project(link) !== '[["ok"]]') process.exit(1);
if (project(control('Selected Org', 'BUTTON'), link) !== '') process.exit(2);
if (project(link, control('Next page', 'A', 'button')) !== '') process.exit(3);
"""
        self.node(harness, visible._BUTTONS + '\nconst data = {rows:[["ok"]], accounts};\n' + visible._ROWS)

    def test_input_button_value_names_the_selected_account(self):
        harness = r"""
function project(value) {
    const button = {tagName:'INPUT', type:'button', value, getAttribute:()=>null,
        querySelector:()=>null, closest:()=>null};
    const visible = () => true, text = () => undefined, accounts = [];
    const document = {querySelectorAll:()=>[button]};
    const argv = ['safari', 'page', 'Selected Org'], label = argv[2];
    BODY
}
if (project(' Selected  Org ') !== '[["ok"]]') process.exit(1);
if (project('Another Org') !== '') process.exit(2);
if (project('Next page') !== '') process.exit(3);
"""
        self.node(harness, visible._BUTTONS + '\nconst data = {rows:[["ok"]], accounts};\n' + visible._ROWS)

    def test_typed_input_values_never_become_account_names(self):
        harness = r"""
function project(type) {
    const input = {tagName:'INPUT', type, value:'Selected Org',
        getAttribute:name => name === 'role' ? 'button' : null,
        querySelector:()=>null, closest:()=>null};
    const visible = () => true, text = () => '', accounts = [];
    const document = {querySelectorAll:()=>[input]};
    BODY
    return JSON.stringify(accounts);
}
if (project('submit') !== '["Selected Org"]') process.exit(1);
for (const type of ['password', 'text', 'email'])
    if (project(type) !== '[]') process.exit(2);
"""
        self.node(harness, visible._BUTTONS)

    def test_pagination_link_without_rel_is_not_missed(self):
        harness = r"""
function project() {
    const link = {value:"Next page", tagName:"A", getAttribute:()=>null,
        querySelector:()=>null, closest:()=>null};
    const visible = () => true, text = b => b.value, accounts = [];
    const document = {querySelectorAll:s => s.includes('a[href]') ? [link] : []};
    BODY
    return "accepted";
}
if (project() !== "") process.exit(1);
"""
        self.node(harness, visible._BUTTONS)

    def test_pagination_names_with_arrows_are_not_missed(self):
        harness = r"""
function project(value) {
    const button = {value, tagName:"BUTTON", getAttribute:()=>null,
        querySelector:()=>null, closest:()=>null};
    const visible = () => true, text = b => b.value, accounts = [];
    const document = {querySelectorAll:() => [button]};
    BODY
    return JSON.stringify(accounts);
}
for (const name of ["Next ›", "Next page →", "Next >", "« Previous", "← Previous page", "Last »"])
    if (project(name) !== "") process.exit(1);
if (project("Selected Org ›") !== '["Selected Org ›"]') process.exit(2);
"""
        self.node(harness, visible._BUTTONS)

    def test_abbreviated_previous_button_rejects_a_partial_grant_table(self):
        table = visible._TABLE.replace("HEADERS", '["Received","State","Balance","Expires"]')
        harness = r"""
function project(value) {
    const cell = value => ({value, colSpan:1, rowSpan:1, querySelector:()=>null});
    const grantTable = {
        tHead:{rows:[{cells:["Received","State","Balance","Expires"].map(cell)}]},
        tBodies:[{rows:[{cells:["Jan 1, 2031","Active","$4 / $10","Feb 1, 2031"].map(cell),
            getAttribute:()=>null, querySelector:()=>null}]}],
        closest:()=>null, querySelector:()=>null, getAttribute:()=>null,
    };
    const button = {tagName:"BUTTON", value, getAttribute:()=>null,
        querySelector:()=>null, closest:()=>null};
    const visible = () => true, text = item => item.value, clean = s => (s || '').trim();
    const rows = [], accounts = [];
    const document = {querySelectorAll:s => s === "table" ? [grantTable] :
        s.includes("button") ? [button] : []};
    return (() => { BODY return "accepted"; })();
}
if (project("Preview credits") !== "accepted") process.exit(1);
for (const name of ["Prev", "Prev page", "‹ Prev", "Previous"])
    if (project(name) !== "") process.exit(2);
"""
        for account_check in ("", visible._BUTTONS):
            self.node(harness, table.replace("ACCOUNT_CHECK", account_check))

    def test_view_more_button_rejects_a_partial_grant_table(self):
        table = visible._TABLE.replace("HEADERS", '["Received","State","Balance","Expires"]')
        harness = r"""
function project(value) {
    const cell = value => ({value, colSpan:1, rowSpan:1, querySelector:()=>null});
    const grantTable = {
        tHead:{rows:[{cells:["Received","State","Balance","Expires"].map(cell)}]},
        tBodies:[{rows:[{cells:["Jan 1, 2031","Active","$4 / $10","Feb 1, 2031"].map(cell),
            getAttribute:()=>null, querySelector:()=>null}]}],
        closest:()=>null, querySelector:()=>null, getAttribute:()=>null,
    };
    const button = {tagName:"BUTTON", value, getAttribute:()=>null,
        querySelector:()=>null, closest:()=>null};
    const visible = () => true, text = item => item.value, clean = s => (s || '').trim();
    const rows = [], accounts = [];
    const document = {querySelectorAll:s => s === "table" ? [grantTable] :
        s.includes("button") ? [button] : []};
    return (() => { BODY return "accepted"; })();
}
if (project("View credits") !== "accepted") process.exit(1);
for (const name of ["Show more", "Load more", "View more", "See more"])
    if (project(name) !== "") process.exit(2);
"""
        for account_check in ("", visible._BUTTONS):
            self.node(harness, table.replace("ACCOUNT_CHECK", account_check))

    def test_rel_token_pagination_control_is_not_missed(self):
        harness = r"""
function project() {
    const link = {value:"Example", tagName:"A",
        getAttribute:name => name === "rel" ? "next nofollow" : null,
        querySelector:()=>null, closest:()=>null};
    const visible = () => true, text = b => b.value, accounts = [];
    const document = {querySelectorAll:s => s.includes('a[rel~="next" i]') ? [link] : []};
    BODY
    return "accepted";
}
if (project() !== "") process.exit(1);
"""
        self.node(harness, visible._BUTTONS)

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
for (const role of ["menu", "listbox", "menuitem", "option"]) {
    const items = [button("Selected Org", role), button("Another Org", role)];
    if (project(button("Selected Org"), ...items) !== '["Selected Org"]') process.exit(2);
    if (project(...items) !== "[]") process.exit(3);
}
const astral = String.fromCodePoint(0x1F600).repeat(65);
if (project(button(astral)) !== JSON.stringify([astral])) process.exit(4);
"""
        self.node(harness, visible._BUTTONS)

    def test_short_account_names_skip_character_array_copies(self):
        harness = r"""
function project(names) {
    let copies = 0;
    const buttons = names.map(value => ({value, getAttribute:()=>null,
        closest:()=>null, querySelector:()=>null}));
    const visible = () => true, text = b => b.value, accounts = [];
    const document = {querySelectorAll:()=>buttons};
    const original = Array.from;
    Array.from = function(value) {
        if (typeof value === "string") copies++;
        return original.call(this, value);
    };
    try {
        BODY
        return {copies, accounts};
    } finally {
        Array.from = original;
    }
}
const names = Array.from({length:20}, (_, i) => "Org " + i);
const short = project(names);
if (JSON.stringify(short.accounts) !== JSON.stringify(names)) process.exit(1);
if (short.copies !== 0) process.exit(2);
const astral = String.fromCodePoint(0x1F600);
const long = project([astral.repeat(65), astral.repeat(129)]);
if (JSON.stringify(long.accounts) !== JSON.stringify([astral.repeat(65)])) process.exit(3);
if (long.copies !== 2) process.exit(4);
"""
        self.node(harness, visible._BUTTONS)

    def test_account_buttons_with_embedded_frames_are_ignored(self):
        harness = r"""
function project(embedded) {
    const button = {value:"Selected Org", getAttribute:()=>null, closest:()=>null,
        querySelector:s => embedded && s.split(",").includes(embedded) ? {} : null};
    const visible = () => true, text = b => b.value, accounts = [];
    const document = {querySelectorAll:() => [button]};
    BODY
    return JSON.stringify(accounts);
}
if (project(false) !== '["Selected Org"]') process.exit(1);
for (const tag of ["form", "iframe", "object", "embed"])
    if (project(tag) !== "[]") process.exit(2);
"""
        self.node(harness, visible._BUTTONS)

    def test_account_buttons_with_aria_hidden_text_are_ignored(self):
        harness = r"""
function project(...hidden) {
    const matches = s => s.includes('[aria-hidden="true" i]') ? hidden.map(textContent => ({textContent})) : [];
    const button = {value:"Selected Org", getAttribute:()=>null, closest:()=>null,
        querySelector:s => matches(s)[0] || null, querySelectorAll:matches};
    const visible = () => true, text = b => b.value, accounts = [];
    const document = {querySelectorAll:() => [button]};
    const argv = ['safari', 'page', 'Selected Org'], label = argv[2];
    BODY
}
if (project() !== '[["ok"]]') process.exit(1);
if (project('Selected Org') !== '') process.exit(2);
// An icon without text conceals nothing, but must not mask text after it.
if (project(' \n ') !== '[["ok"]]') process.exit(3);
if (project('', 'Selected Org') !== '') process.exit(4);
"""
        self.node(harness, visible._BUTTONS + '\nconst data = {rows:[["ok"]], accounts};\n' + visible._ROWS)

    def test_account_buttons_with_loading_contents_are_ignored(self):
        harness = r"""
function project(busy) {
    const button = {value:"Selected Org", getAttribute:()=>null, closest:()=>null,
        querySelector:s => busy && s.includes('[aria-busy="true" i]') ? {} : null};
    const visible = () => true, text = b => b.value, accounts = [];
    const document = {querySelectorAll:() => [button]};
    BODY
    return JSON.stringify(accounts);
}
if (project(false) !== '["Selected Org"]') process.exit(1);
if (project(true) !== "[]") process.exit(2);
"""
        self.node(harness, visible._BUTTONS)

    def test_pagination_controls_count_when_not_visible(self):
        harness = r"""
function project() {
    const org = {value:"Selected Org", getAttribute:()=>null, querySelector:()=>null, closest:()=>null};
    const pager = {value:"Next page", getAttribute:()=>null, querySelector:()=>null, closest:()=>null};
    const visible = b => b === org, text = b => b.value, accounts = [];
    const document = {querySelectorAll:() => [org, pager]};
    BODY
    return JSON.stringify(accounts);
}
if (project() !== "") process.exit(1);
"""
        self.node(harness, visible._BUTTONS)

    def test_pagination_buttons_skip_account_container_scans(self):
        harness = r"""
function project() {
    let scans = 0;
    const button = {value:"Next page", getAttribute:()=>null,
        closest:()=>{ scans++; return null; },
        querySelector:()=>{ scans++; return null; }};
    const visible = () => true, text = b => b.value, accounts = [];
    const document = {querySelectorAll:() => [button]};
    const result = (() => { BODY return "accepted"; })();
    return {scans, result};
}
const {scans, result} = project();
if (result !== "") process.exit(1);
if (scans !== 0) process.exit(2);
"""
        self.node(harness, visible._BUTTONS)

    def test_irrelevant_buttons_skip_visibility_checks(self):
        harness = r"""
function project() {
    let checks = 0;
    const button = (value, area) => ({value, getAttribute:() => null, querySelector:() => null,
        closest:s => area && s.includes(area) ? {} : null});
    const visible = () => { checks++; return true; };
    const text = b => b.value, accounts = [];
    // Loading account text cannot prove which account is selected.
    const buttons = [button("Selected Org"), button("Loading Org", 'aria-busy')];
    for (let i = 0; i < 10; i++) {
        buttons.push(button("Action " + i, "table"));
        buttons.push(button("Submit " + i, "form"));
        buttons.push(button("Option " + i, '[role="menu"]'));
        buttons.push(button(""));
    }
    const document = {querySelectorAll:() => buttons};
    BODY
    return {checks, accounts};
}
const {checks, accounts} = project();
if (JSON.stringify(accounts) !== '["Selected Org"]') process.exit(1);
if (checks !== 1) process.exit(2);
"""
        self.node(harness, visible._BUTTONS)

    def test_meter_without_a_reset_does_not_hide_the_only_known_one(self):
        harness = r"""
const all = e => [e, ...e.kids.flatMap(all)];
const node = (text, ...kids) => {
    const self = {text, kids, querySelectorAll:() => all(self).filter(e => e.meter),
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
const meter = () => Object.assign(node(""), {meter:true, getAttribute:() => "38% used"});
const card = (name, reset) => node("", node(name), meter(), node(reset));
let panel, loading = false;
function project(...cards) {
    const visible = e => !e.hidden, clean = s => s.trim(), text = e => e.text, rows = [];
    panel = node("", node("", ...cards));
    node("", panel).busy = loading;
    const meters = panel.querySelectorAll;
    panel.querySelectorAll = s => s.startsWith("h1") ? [node("Usage")] : meters();
    const document = {querySelectorAll:() => [panel]};
    BODY
    return JSON.stringify(rows);
}
const week = () => card("This week", "Resets Monday 3:30 PM");
const read = '[["This week","38% used","Resets Monday 3:30 PM"]]';
if (project(week(), card("Extra usage", "")) !== read) process.exit(1);
if (project(card("Extra usage", ""), week()) !== read) process.exit(2);
// A reset beside another meter says nothing about a card that is still loading.
if (project(card("This week", ""), card("Extra usage", "Resets Monday 3:30 PM")) !== "") process.exit(3);
// A known meter still loading must not leave another meter as a partial reading.
if (project(week(), card("24-hour limit", "")) !== "") process.exit(7);
// A page that says it is loading can show 0% before the real number.
if (project(week(), Object.assign(card("Extra usage", ""), {busy:true})) !== "") process.exit(4);
loading = true;
if (project(week()) !== "") process.exit(5);
loading = false;
// A hidden meter must not leave a partial dashboard reading.
const hidden = card("24-hour limit", "Resets Monday 3:30 PM");
hidden.kids[1].hidden = true;
if (project(week(), hidden) !== "") process.exit(6);
// Neither must a visible meter whose card is cut off by the window edge.
const cut = Object.assign(card("24-hour limit", "Resets Monday 3:30 PM"), {hidden:true});
if (project(week(), cut) !== "") process.exit(8);
"""
        self.node(harness, visible._METERS)

    def test_excess_meter_cards_stop_before_their_text_is_read(self):
        harness = r"""
const all = e => [e, ...e.kids.flatMap(all)];
const node = (text, ...kids) => {
    const self = {text, kids, querySelectorAll:() => all(self).filter(e => e.meter),
        closest:s => {
            if (s.includes('busy')) return null;
            for (let e = self; e; e = e.parentElement) if (e.dialog) return e;
            return null;
        },
        querySelector:() => null,
        get innerText() { reads++; return all(self).map(e => e.text).filter(Boolean).join('\n'); }};
    for (const kid of kids) kid.parentElement = self;
    return self;
};
let reads = 0;
const card = () => {
    const meter = Object.assign(node(''), {meter:true, getAttribute:() => '38% used'});
    return node('', node('This week'), meter, node('Resets Monday 3:30 PM'));
};
const cards = Array.from({length:40}, card);
const heading = node('Usage');
const dialog = node('', heading, ...cards);
dialog.dialog = true;
const meters = dialog.querySelectorAll;
dialog.querySelectorAll = s => s.startsWith('h1') ? [heading] : meters();
const visible = () => true, clean = s => s.trim(), text = e => e.text, rows = [];
const document = {querySelectorAll:() => [dialog]};
const result = (() => { BODY return 'accepted'; })();
if (result !== '') process.exit(1);
if (reads !== 33) process.exit(2);
"""
        self.node(harness, visible._METERS)

    def test_shared_meter_ancestors_are_scanned_once(self):
        harness = r"""
function project() {
    let scans = 0;
    const all = e => [e, ...e.kids.flatMap(all)];
    const node = (text, ...kids) => {
        const self = {text, kids, innerText:'', querySelectorAll:() => all(self).filter(e => e.meter),
            closest(s) {
                if (s.includes('busy')) return null;
                for (let e = self; e; e = e.parentElement) if (e.dialog) return e;
                return null;
            },
            querySelector:() => null};
        for (const kid of kids) kid.parentElement = self;
        return self;
    };
    const cards = Array.from({length:20}, () =>
        node('', Object.assign(node(''), {meter:true, getAttribute:() => '38% used'})));
    const wrapper = node('', ...cards);
    const heading = node('Usage');
    const panel = node('', heading, wrapper);
    panel.dialog = true;
    const wrapperMeters = wrapper.querySelectorAll;
    wrapper.querySelectorAll = () => { scans++; return wrapperMeters(); };
    const meters = panel.querySelectorAll;
    panel.querySelectorAll = s => s.startsWith('h1') ? [heading] : meters();
    const visible = () => true, clean = s => s.trim(), text = e => e.text, rows = [];
    const document = {querySelectorAll:() => [panel]};
    BODY
    return {scans, count:rows.length};
}
const {scans, count} = project();
if (count !== 0) process.exit(1);
if (scans !== 1) process.exit(2);
"""
        self.node(harness, visible._METERS)

    def test_duplicate_usage_dialogs_stop_after_the_second_match(self):
        harness = r"""
function project() {
    let checks = 0;
    const dialogs = Array.from({length:20}, () => {
        const dialog = {querySelectorAll:()=>[heading]};
        const heading = {value:'Usage', closest:()=>dialog};
        return dialog;
    });
    const visible = () => { checks++; return true; };
    const text = h => h.value, rows = [];
    const document = {querySelectorAll:()=>dialogs};
    const result = (() => { BODY return 'accepted'; })();
    return {checks, result};
}
const {checks, result} = project();
if (result !== '') process.exit(1);
// One heading and one dialog for each of the first two matches.
if (checks !== 4) process.exit(2);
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

    def test_meter_wrappers_without_a_name_and_reset_skip_visibility_checks(self):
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
    const cards = Array.from({length:20}, () => {
        const bar = Object.assign(node(""), {meter:true, getAttribute:() => "38% used"});
        const wrapped = node("", node("", node("", bar)));
        return node("", node("This week"), wrapped, node("Resets Monday 3:30 PM"));
    });
    const heading = node("Usage");
    const panel = node("", heading, ...cards);
    panel.dialog = true;
    const meters = panel.querySelectorAll;
    panel.querySelectorAll = s => s.startsWith("h1") ? [heading] : meters();
    const visible = () => { checks++; return true; };
    const clean = s => s.trim(), text = e => e.text, rows = [];
    const document = {querySelectorAll:() => [panel]};
    BODY
    return {checks, count:rows.length};
}
const {checks, count} = project();
if (count !== 20) process.exit(1);
// 1 heading, 1 dialog, 20 meters and 20 cards, but none of the 60 wrappers.
if (checks !== 42) process.exit(2);
"""
        self.node(harness, visible._METERS)

    def test_meter_card_with_form_or_iframe_is_ignored(self):
        harness = r"""
const all = e => [e, ...e.kids.flatMap(all)];
const node = (text, ...kids) => {
    const self = {text, kids, querySelectorAll:() => all(self).filter(e => e.meter),
        closest:s => s.includes("busy") ? null : panel,
        querySelector:s => all(self).find(e => e.tag && s.split(",").includes(e.tag)) || null,
        get innerText() { return all(self).map(e => e.text).filter(Boolean).join("\n"); }};
    for (const kid of kids) kid.parentElement = self;
    return self;
};
const meter = () => Object.assign(node(""), {meter:true, getAttribute:() => "38% used"});
let panel;
function project(extra) {
    const visible = () => true, clean = s => s.trim(), text = e => e.text, rows = [];
    const card = node("", node("This week"), meter(), node("Resets Monday 3:30 PM"), ...(extra ? [extra] : []));
    panel = node("", card);
    const meters = panel.querySelectorAll;
    panel.querySelectorAll = s => s.startsWith("h1") ? [node("Usage")] : meters();
    const document = {querySelectorAll:() => [panel]};
    BODY
    return JSON.stringify(rows);
}
if (project() !== '[["This week","38% used","Resets Monday 3:30 PM"]]') process.exit(1);
for (const tag of ["form", "iframe", "object", "embed"]) {
    if (project(Object.assign(node(""), {tag})) !== "[]") process.exit(2);
}
"""
        self.node(harness, visible._METERS)

    def test_meter_dialog_inside_form_is_ignored(self):
        harness = r"""
const all = e => [e, ...e.kids.flatMap(all)];
const node = (text, ...kids) => {
    const self = {text, kids, querySelectorAll:() => all(self).filter(e => e.meter),
        closest(s) {
            if (s.includes("form") && inForm) return {};
            if (s.includes("busy")) return null;
            return panel;
        },
        querySelector:() => null,
        get innerText() { return all(self).map(e => e.text).filter(Boolean).join("\n"); }};
    for (const kid of kids) kid.parentElement = self;
    return self;
};
const meter = () => Object.assign(node(""), {meter:true, getAttribute:() => "38% used"});
let panel, inForm = false;
function project(insideForm) {
    inForm = insideForm;
    const visible = () => true, clean = s => s.trim(), text = e => e.text, rows = [];
    const card = node("", node("This week"), meter(), node("Resets Monday 3:30 PM"));
    panel = node("", card);
    const meters = panel.querySelectorAll;
    panel.querySelectorAll = s => s.startsWith("h1") ? [node("Usage")] : meters();
    const document = {querySelectorAll:() => [panel]};
    BODY
    return JSON.stringify(rows);
}
if (project(false) !== '[["This week","38% used","Resets Monday 3:30 PM"]]') process.exit(1);
if (project(true) !== "") process.exit(2);
"""
        self.node(harness, visible._METERS)

    def test_meter_inside_a_form_rejects_the_dashboard(self):
        harness = r"""
function project(form) {
    const meter = {getAttribute:()=>"38% used"};
    const card = {innerText:"This week\nResets Monday 3:30 PM",
        querySelectorAll:()=>[meter], querySelector:()=>null};
    const panel = {closest:()=>null,
        querySelector:s => form && s.split(",").includes('form div[role="meter"]') ? meter : null,
        querySelectorAll:s => s.startsWith("h1") ? [{closest:()=>panel}] : [meter]};
    meter.parentElement = card;
    card.parentElement = panel;
    meter.closest = () => panel;
    const visible = () => true, clean = s => s.trim(), text = () => "Usage", rows = [];
    const document = {querySelectorAll:()=>[panel]};
    BODY
    return JSON.stringify(rows);
}
if (project(false) !== '[["This week","38% used","Resets Monday 3:30 PM"]]') process.exit(1);
if (project(true) !== "") process.exit(2);
"""
        self.node(harness, visible._METERS)

    def test_editable_meter_rejects_the_dashboard(self):
        harness = r"""
function project(editable) {
    const meter = {getAttribute:()=>"38% used"};
    const card = {innerText:"This week\nResets Monday 3:30 PM",
        querySelectorAll:()=>[meter], querySelector:()=>null};
    const panel = {closest:()=>null,
        querySelector:s => editable && s.split(",").includes('[contenteditable] div[role="meter"]') ? meter : null,
        querySelectorAll:s => s.startsWith("h1") ? [{closest:()=>panel}] : [meter]};
    meter.parentElement = card;
    card.parentElement = panel;
    meter.closest = () => panel;
    const visible = () => true, clean = s => s.trim(), text = () => "Usage", rows = [];
    const document = {querySelectorAll:()=>[panel]};
    BODY
    return JSON.stringify(rows);
}
if (project(false) !== '[["This week","38% used","Resets Monday 3:30 PM"]]') process.exit(1);
if (project(true) !== "") process.exit(2);
"""
        self.node(harness, visible._METERS)

    def test_meter_card_with_aria_hidden_text_is_not_evidence(self):
        harness = r"""
function project(...hidden) {
    const meter = {getAttribute:()=>"38% used"};
    const matches = s => s === '[aria-hidden="true" i]' ? hidden.map(textContent => ({textContent})) : [];
    const card = {innerText:"This week\nResets Monday 3:30 PM",
        querySelectorAll:s => s.includes("meter") ? [meter] : matches(s),
        querySelector:s => matches(s)[0] || null};
    const panel = {closest:()=>null, querySelector:()=>null,
        querySelectorAll:s => s.startsWith("h1") ? [{closest:()=>panel}] : [meter]};
    meter.parentElement = card;
    card.parentElement = panel;
    meter.closest = () => panel;
    const visible = () => true, clean = s => s.trim(), text = () => "Usage", rows = [];
    const document = {querySelectorAll:()=>[panel]};
    BODY
    return JSON.stringify(rows);
}
const read = '[["This week","38% used","Resets Monday 3:30 PM"]]';
if (project() !== read || project(' ') !== read) process.exit(1);
if (project('Resets Monday 3:30 PM') !== "") process.exit(2);
if (project('', 'This week') !== "") process.exit(3);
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

    def test_window_list_is_read_once_per_focus_check(self):
        harness = r"""
const ObjC = {import() {}, unwrap:x => x};
const $ = {NSWorkspace:{sharedWorkspace:{frontmostApplication:{bundleIdentifier:"com.apple.Safari"}}}};
let reads = 0;
const tab = {url:() => "https://claude.ai/new", index:() => 1};
const Application = () => ({running:() => true,
    get windows() { reads++; return [{currentTab:tab, id:() => 7}]; },
    doJavaScript:() => '{"rows":[["This week"]],"accounts":[]}'});
BODY
if (run(["safari", URLS]) !== '[["This week"]]') process.exit(1);
if (reads !== 2) process.exit(2);
""".replace("URLS", json.dumps(visible._PROFILES["claude"][0]))
        self.node(harness, visible._PROGRAMS["claude", False])

    def test_empty_browser_output_skips_second_focus_check(self):
        harness = r"""
const ObjC = {import() {}, unwrap:x => x};
const $ = {NSWorkspace:{sharedWorkspace:{frontmostApplication:{bundleIdentifier:"com.apple.Safari"}}}};
let reads = 0;
const tab = {url:() => "https://claude.ai/new", index:() => 1};
const Application = () => ({running:() => true,
    get windows() { reads++; return [{currentTab:tab, id:() => 7}]; },
    doJavaScript:() => ""});
BODY
if (run(["safari", URLS]) !== "") process.exit(1);
if (reads !== 1) process.exit(2);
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
        self.assertEqual(first.args[0][-3:], ["chrome", URL, LABEL])
        self.assertEqual(second.args[0][-3:], ["safari", self.args[3], self.args[5]])
        self.assertNotIn(LABEL, first.args[0][4])
        self.assertEqual(first.kwargs["stdin"], subprocess.DEVNULL)
        self.assertEqual(first.kwargs["stderr"], subprocess.DEVNULL)
        self.assertEqual(set(first.kwargs["env"]), {"PATH"})
        self.assertGreater(self.child.wait.call_args.kwargs["timeout"], 0)
        self.assertLessEqual(self.child.wait.call_args.kwargs["timeout"], 5)

    def test_jxa_program_embeds_page_script_once_across_urls(self):
        urls = [f"https://example.com/page/{i}" for i in range(20)]
        program = visible._program(visible._MATCH, visible._CAPTURE, urls)
        self.assertEqual(program.count("createTreeWalker"), 1)
        self.assertEqual(visible._SCRIPT.count("createTreeWalker"), 1)
        self.assertEqual(visible._PROGRAMS["claude", False].count("aria-valuetext"), 1)

    def test_untrusted_label_never_reaches_the_browser_command(self):
        for label in ("", " credits", "Promotional credits\n", "a" * 97,
                      "credits;rm"):
            with self.assertRaises(ValueError):
                visible.read_visible("chrome", URL, label)
        self.spawn.assert_not_called()

    def test_read_visible_explains_invalid_arguments(self):
        cases = (
            ("firefox", URL, LABEL, "^Unsupported browser\\. Use 'chrome' or 'safari'\\.$"),
            ("chrome", "https://example.com/usage", LABEL,
             "^Unsupported URL\\. Use an exact URL listed by --help and retry\\.$"),
            ("chrome", URL, "bad;label",
             "^Invalid label\\. Use 1 to 96 ASCII letters, digits, spaces or \\(\\)/\\._-; "
             "start with a letter or digit and omit surrounding spaces\\.$"),
        )
        for browser, url, label, pattern in cases:
            with self.assertRaisesRegex(ValueError, pattern):
                visible.read_visible(browser, url, label)
        self.spawn.assert_not_called()

    def test_invalid_label_guidance_describes_characters_and_spacing(self):
        for label in (" credits", "credits ", "_credits", "crédits", "credits;", "x" * 97):
            with self.assertRaises(ValueError) as caught:
                visible.read_visible("chrome", URL, label)
            self.assertEqual(str(caught.exception),
                             "Invalid label. Use 1 to 96 ASCII letters, digits, spaces or ()/._-; "
                             "start with a letter or digit and omit surrounding spaces.")
        self.spawn.assert_not_called()

    def test_browser_output_is_validated_before_leaving_read_visible(self):
        self.read.return_value = PRIVATE.encode() + b"\r\n"
        with self.assertRaisesRegex(ValueError, "^" + NO_OBSERVATION.strip() + "$"):
            visible.read_visible("chrome", URL, LABEL)

    def test_percentage_numbers_are_parsed_once(self):
        with patch("visible.Fraction", wraps=visible.Fraction) as fraction:
            for _ in range(20):
                self.assertEqual(visible._percentage("38% used"), (38, "used"))
            self.assertEqual(fraction.call_count, 20)
            self.assertIsNone(visible._percentage("101% used"))
            self.assertEqual(fraction.call_count, 21)
            self.assertIsNone(visible._percentage("not a percentage"))
            self.assertEqual(fraction.call_count, 21)

    def test_read_visible_rejects_percentages_above_100(self):
        for value in ("101%", "100.5% used", "999% remaining"):
            self.read.return_value = (value + "\n").encode()
            with self.assertRaisesRegex(ValueError, "^" + NO_OBSERVATION.strip() + "$"):
                visible.read_visible("chrome", URL, LABEL)
        self.read.return_value = b"100% used\n"
        self.assertEqual(visible.read_visible("chrome", URL, LABEL), "100% used")

    def test_read_visible_reports_timeout_read_failure_and_no_observation(self):
        self.read.return_value = b"\n"
        with self.assertRaisesRegex(ValueError, "^" + NO_OBSERVATION.strip() + "$"):
            visible.read_visible("chrome", URL, LABEL)
        self.child.wait.side_effect = subprocess.TimeoutExpired(PRIVATE, 5)
        with self.assertRaisesRegex(ValueError, "^" + TIMED_OUT.strip() + "$"):
            visible.read_visible("chrome", URL, LABEL)
        self.child.wait.side_effect = None
        self.child.wait.return_value = 1
        with self.assertRaisesRegex(ValueError, "^" + READ_FAILED.strip() + "$"):
            visible.read_visible("chrome", URL, LABEL)

    def test_repeated_spaces_in_a_label_match_the_collapsed_page_line(self):
        visible.read_visible("chrome", URL, "Promotional  credits")
        self.assertEqual(self.spawn.call_args.args[0][-1], "Promotional credits")

    def test_exact_page_only(self):
        for url in (URL.upper(), URL + "/", URL + "?secret=" + PRIVATE, URL + "#billing",
                    URL.replace("https:", "http:"), URL.replace(".com/", ".com.example/"),
                    URL.replace("platform.", "user@platform."), "https://example.com/usage"):
            self.args[3] = url
            self.observe(error=INVALID_URL)
        self.spawn.assert_not_called()

    def test_unsupported_url_option_names_where_to_find_exact_urls(self):
        self.args[3] = URL + "/"
        self.observe(error=INVALID_URL)
        self.spawn.assert_not_called()

    def test_reject_bad_options_before_automation(self):
        for mode in (AMOUNT + ["--percent-used"],
                     AMOUNT + ["--url", URL], AMOUNT + ["--limit-cents=100"],
                     AMOUNT + ["--unknown", PRIVATE]):
            self.observe(mode, error=INVALID_OPTIONS)
        self.spawn.assert_not_called()

    def test_unsupported_browser_option_names_the_supported_browsers(self):
        for browser in ("firefox", "CHROME"):
            self.args[1] = browser
            self.observe(error="Unsupported browser. Use 'chrome' or 'safari' and retry.\n")
        self.spawn.assert_not_called()

    def test_invalid_window_name_says_what_to_correct(self):
        for name in ("../private", "weekly limit", "promo.1", "", "a" * 97):
            self.args[7] = name
            self.observe(error=(
                "The window name is invalid, so the browser was not read. Set --window to "
                "1 to 96 ASCII letters, digits, underscores or hyphens, then retry.\n"))
        self.spawn.assert_not_called()

    def test_missing_options_are_named(self):
        group = ("The browser was not read: one of the arguments --limit-cents --percent-used "
                 "--percent-remaining is required. Add what is missing and retry.\n")
        self.observe([], error=group)
        self.observe(["--unknown", PRIVATE], error=group)
        self.args = self.args[:8]
        self.observe(error=("The browser was not read: the following arguments are required: "
                            "--reset-at. Add what is missing and retry.\n"))
        self.spawn.assert_not_called()

    def test_option_without_its_value_is_named(self):
        self.observe(["--limit-cents"], error=(
            "The browser was not read: argument --limit-cents: expected one argument. "
            "Add what is missing and retry.\n"))
        self.args = self.args[:9]
        self.observe(error=(
            "The browser was not read: argument --reset-at: expected one argument. "
            "Add what is missing and retry.\n"))
        self.spawn.assert_not_called()

    def test_invalid_label_option_says_what_to_correct(self):
        for label in ("Promotional credits:", "", "a\nb", "a'; alert(1)"):
            self.args[5] = label
            self.observe(error=(
                "Invalid label. Use 1 to 96 ASCII letters, digits, spaces or ()/._-; "
                "start with a letter or digit and omit surrounding spaces.\n"))
        self.spawn.assert_not_called()

    def test_grant_limit_that_is_not_a_whole_number_says_to_use_cents(self):
        for limit in ("12.34", PRIVATE):
            self.observe(["--limit-cents", limit], error=(
                "The grant limit is not a whole number, so the browser was not read. Set "
                "--limit-cents to a whole number of cents and retry.\n"))
        self.spawn.assert_not_called()

    def test_nonpositive_grant_limit_says_what_to_correct(self):
        for limit in ("0", "-1"):
            self.observe(["--limit-cents", limit], error=(
                "The grant limit must be at least 1 cent. Check the original grant "
                "and enter --limit-cents in cents, then retry.\n"))
        self.spawn.assert_not_called()

    def test_oversized_grant_limit_says_what_to_correct(self):
        self.observe(["--limit-cents", "100000000000001"], error=(
            "The grant limit exceeds 100000000000000 cents. Check the original grant "
            "and enter --limit-cents in cents within that limit, then retry.\n"))
        self.spawn.assert_not_called()

    def test_grant_and_percentage_rounding(self):
        for text, mode, expected in (
            ("$0.00", AMOUNT, 0), ("$500", AMOUNT, 10000),
            ("$1,234.56", ["--limit-cents", "200000"], 6172),
            ("$1,000,000,000,000", ["--limit-cents", "100000000000000"], 10000),
            ("21.005% used", ["--percent-used"], 7899),
            ("21.005% remaining", ["--percent-remaining"], 2100),
            ("100%", ["--percent-used"], 0), ("0%", ["--percent-used"], 10000),
        ):
            self.read.return_value = (text + "\n").encode()
            self.observe(mode, expected)

    def test_percentage_direction_mismatch_says_what_to_check(self):
        for shown, selected in (("remaining", "used"), ("used", "remaining")):
            self.read.return_value = ("30% " + shown + "\n").encode()
            self.observe(["--percent-" + selected], error=(
                f"The visible percentage says {shown}, but --percent-{selected} "
                "was selected. Check --label and the percentage direction, then retry.\n"))

    def test_wrong_kind_of_value_names_the_option_to_use(self):
        self.read.return_value = b"9%\n"
        self.observe(error="The visible value is a percentage. Check --label, or use "
                           "--percent-used or --percent-remaining, then retry.\n")
        self.read.return_value = b"$45\n"
        for mode in ("--percent-used", "--percent-remaining"):
            self.observe([mode], error="The visible value is a dollar amount. Check --label, "
                                       "or use --limit-cents, then retry.\n")

    def test_wrong_kind_requires_a_value_in_the_other_format(self):
        for value, mode in (("-$12", AMOUNT), ("credits", AMOUNT), ("101%", AMOUNT),
                            ("$1,2.0", ["--percent-used"])):
            with patch("visible.read_visible", return_value=value):
                self.observe(mode)

    def test_balance_above_grant_says_to_check_the_limit(self):
        self.read.return_value = b"$500.01\n"
        self.observe(error="The visible balance exceeds --limit-cents. Check the original grant "
                           "and --limit-cents, then retry.\n")

    def test_overlong_browser_output_stops_the_producer(self):
        self.read.return_value = b"$" + b"1" * 300 + b"\n"
        self.observe(error=("The browser read returned more output than this reader allows. "
                            "Check the front tab and retry.\n"))
        self.child.kill.assert_called_once()

    def test_overlong_browser_output_after_exit_still_reports_oversized_output(self):
        self.read.return_value = b"$" + b"1" * 300 + b"\n"
        self.child.kill.side_effect = ProcessLookupError
        self.observe(error=("The browser read returned more output than this reader allows. "
                            "Check the front tab and retry.\n"))
        self.child.kill.assert_called_once()

    def test_split_pipe_output_is_reassembled(self):
        self.read.side_effect = [b"$12", b".34\n", b""]
        self.observe(expected=246)

    def test_expired_reset_time_says_to_set_a_future_time(self):
        self.args[9] = str(NOW)
        self.observe(error=EXPIRED_RESET)
        self.spawn.assert_not_called()

    def test_out_of_range_reset_time_says_to_use_unix_seconds(self):
        self.args[9] = str(RESET * 1000)
        self.observe(error="The reset time is out of range. Set --reset-at to a future Unix "
                           "timestamp in seconds and retry.\n")
        self.spawn.assert_not_called()

    def test_reset_time_that_is_not_a_number_says_to_use_unix_seconds(self):
        for value in ("2027-01-01", "1798761600.5", "", PRIVATE):
            self.args[9] = value
            self.observe(error=(
                "The reset time is not a whole number, so the browser was not read. Set "
                "--reset-at to a future Unix timestamp in seconds and retry.\n"))
        self.spawn.assert_not_called()

    def test_non_macos_platform_reports_unsupported_os(self):
        self.mock("visible.sys.platform", "linux")
        self.observe(error="Reading the browser directly is only supported on macOS. "
                           "Run this on a Mac and retry.\n")
        self.spawn.assert_not_called()

    def test_ambiguous_missing_private_or_invalid_output(self):
        # The automation returns empty for missing focus, changed URL,
        # mismatched labels and multiple visible matches.
        for result in (b"", b"\n", b"$1\n$2\n", b"$10.99 $20.00\n", b"$1.25",
                       b"$1,2.0\n", b"-$12\n", b"$1.999\n",
                       b"$1\xff\n", PRIVATE.encode() * 8 + b"\n"):
            self.read.return_value = result
            self.observe()
        for result in (b"101%\n", b"-0.5%\n"):
            self.read.return_value = result
            self.observe(["--percent-used"])

    def test_invalid_utf8_from_read_visible_does_not_leak_browser_data(self):
        self.read.return_value = PRIVATE.encode() + b"\xff\n"
        with self.assertRaises(ValueError) as caught:
            visible.read_visible("chrome", URL, LABEL)
        self.assertNotIsInstance(caught.exception, UnicodeDecodeError)
        self.assertNotIn(PRIVATE, repr(caught.exception))
        self.assertFalse(hasattr(caught.exception, "object"))
        self.assertIsNone(caught.exception.__context__)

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

    def test_timeout_after_process_exit_still_reports_timeout(self):
        self.child.wait.side_effect = subprocess.TimeoutExpired(PRIVATE, 5)
        self.child.kill.side_effect = ProcessLookupError
        self.observe(error=TIMED_OUT)
        self.child.kill.assert_called_once()

    def test_interrupted_read_stops_the_browser_process(self):
        self.child.wait.side_effect = KeyboardInterrupt
        with self.assertRaises(KeyboardInterrupt):
            visible.read_visible("chrome", URL, LABEL)
        self.child.kill.assert_called_once()

    def test_backward_clock_during_a_read_says_to_check_the_clock(self):
        self.clock.side_effect = [NOW, NOW - 1]
        self.observe(error=("The system clock moved backward during the browser read. "
                            "Check the system clock and retry.\n"))

    def test_backward_clock_within_a_second_is_rejected(self):
        self.clock.side_effect = [NOW + 0.9, NOW + 0.1]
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
                            "Open the exact page given by --url in the front tab, keep that tab "
                            "focused, check the exact label given by --label, and retry.\n"))

    def test_pipe_read_failure_stops_the_browser_process(self):
        stopped = threading.Event()
        self.read.side_effect = OSError("closed pipe")
        self.child.kill.side_effect = stopped.set

        def wait(timeout):
            if not stopped.wait(0.2):
                raise subprocess.TimeoutExpired("osascript", timeout)
            return 1

        self.child.wait.side_effect = wait
        self.observe(error=READ_FAILED)
        self.child.kill.assert_called_once()

    def test_reader_thread_that_cannot_start_stops_the_browser_process(self):
        self.mock("visible.threading.Thread.start",
                  side_effect=RuntimeError("can't start new thread"))
        self.observe(error=("The computer could not start another thread, so the browser was not "
                            "read. Close some programs and retry.\n"))
        self.child.kill.assert_called_once()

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

    def test_dashboard_chunks_are_appended_without_copying_prior_output(self):
        rows = [["This week", "13% used", "Resets Saturday 4:15 AM"]]
        payload = (json.dumps(rows).ljust(1999) + "\n").encode()
        chunks = iter(bytes([value]) for value in payload)
        appended = []

        class Buffer(bytearray):
            def extend(self, chunk):
                appended.append(len(chunk))
                super().extend(chunk)

        self.mock("visible.bytearray", Buffer, create=True)
        self.read.side_effect = lambda fd, count: next(chunks, b"")
        self.assertEqual(visible.capture_dashboard("safari", "claude"), rows)
        self.assertEqual(len(appended), 2000)
        self.assertEqual(sum(appended), len(payload))

    def test_dashboard_times_out_if_stdout_stays_open(self):
        started, release, finished = threading.Event(), threading.Event(), threading.Event()

        def read(fd, count):
            started.set()
            release.wait()
            finished.set()
            return b""

        def wait(timeout):
            self.assertTrue(started.wait(1))
            return 0

        self.read.side_effect = read
        self.child.wait.side_effect = wait
        self.mock("visible.time.monotonic", side_effect=[0, 0, 5])
        try:
            with self.assertRaisesRegex(ValueError, "^" + TIMED_OUT.strip() + "$"):
                visible.capture_dashboard("safari", "claude")
            # Popen must not close the pipe under the reader that is still using it.
            self.assertIsNone(self.child.stdout)
        finally:
            release.set()
            self.assertTrue(finished.wait(1))

    def test_stdout_timeout_stops_the_browser_producer(self):
        started, release, finished = threading.Event(), threading.Event(), threading.Event()

        def read(fd, count):
            started.set()
            release.wait()
            finished.set()
            return b""

        def wait(timeout):
            self.assertTrue(started.wait(1))
            return 0

        self.read.side_effect = read
        self.child.wait.side_effect = wait
        self.child.kill.side_effect = release.set
        self.mock("visible.time.monotonic", side_effect=[0, 0, 5])
        try:
            with self.assertRaisesRegex(ValueError, "^" + TIMED_OUT.strip() + "$"):
                visible.capture_dashboard("safari", "claude")
            self.child.kill.assert_called_once()
        finally:
            release.set()
            self.assertTrue(finished.wait(1))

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

    def test_organization_is_data_and_never_part_of_the_program(self):
        rows = [["Jan 1, 2031", "Active", "$0.19", "Jan 1, 2032"]]
        self.read.return_value = (json.dumps(rows) + "\n").encode()
        for account in ("Sample   Org", "-e Another Org"):
            self.assertEqual(visible.capture_dashboard("chrome", "openai", account), rows)
        first, second = self.spawn.call_args_list
        self.assertEqual(first.args[0][:-1], second.args[0][:-1])
        self.assertEqual(first.args[0][-1], "Sample Org")
        self.assertEqual(first.args[0][-4:-1], ["--", "chrome", visible._PROFILES["openai"][0]])
        self.assertEqual(second.args[0][-1], "-e Another Org")
        self.assertNotIn("Sample Org", first.args[0][4])
        self.assertIn("querySelectorAll('button", first.args[0][4])

    def test_dashboard_rejects_unknown_scopes_before_reading(self):
        cases = (
            ("firefox", "claude", None, "^Unsupported browser\\. Use 'chrome' or 'safari'\\.$"),
            ("chrome", "unknown", None,
             "^Unsupported dashboard source\\. Use one of: anthropic, claude, openai\\.$"),
            ("chrome", ["claude"], None,
             "^Unsupported dashboard source\\. Use one of: anthropic, claude, openai\\.$"),
            ("chrome", URL, None,
             "^Unsupported dashboard source\\. Use one of: anthropic, claude, openai\\.$"),
            ("chrome", "claude", "Sample",
             "^Account matching is not supported for claude\\. Omit account and retry\\.$"),
            ("chrome", "openai", "  ",
             "^Invalid account name\\. Pass 1 to 128 printable characters\\.$"),
            ("chrome", "anthropic", "x" * 129,
             "^Invalid account name\\. Pass 1 to 128 printable characters\\.$"),
        )
        for browser, source, account, pattern in cases:
            with self.assertRaisesRegex(ValueError, pattern):
                visible.capture_dashboard(browser, source, account)
        self.spawn.assert_not_called()

    def test_nonprintable_account_names_are_rejected_before_reading(self):
        for account in ("\tSample Org", "Sample\nOrg", "Sample Org\r"):
            with self.assertRaisesRegex(
                    ValueError,
                    "^Invalid account name\\. Pass 1 to 128 printable characters\\.$"):
                visible.capture_dashboard("chrome", "openai", account)
        self.spawn.assert_not_called()

    def test_account_name_length_is_checked_before_whitespace_is_collapsed(self):
        rows = [["Jan 1, 2031", "Active", "$0.19", "Jan 1, 2032"]]
        self.read.return_value = (json.dumps(rows) + "\n").encode()
        account = "x" * 64 + "  " + "y" * 63
        self.assertEqual(len(account), 129)
        with self.assertRaisesRegex(
                ValueError,
                "^Invalid account name\\. Pass 1 to 128 printable characters\\.$"):
            visible.capture_dashboard("chrome", "openai", account)
        self.spawn.assert_not_called()
        normalized = "x" * 64 + " " + "y" * 63
        self.assertEqual(len(normalized), 128)
        self.assertEqual(visible.capture_dashboard("chrome", "openai", normalized), rows)

    def test_dashboard_missing_or_malformed_data_is_private(self):
        for raw in (b"\n", b"[]\n", b"[[1,2,3]]\n", b'[["This week","0%"]]\n',
                    b'[["Other","0%","Resets later"]]\n', b'[["Fable","0%","?"]]\n',
                    b'[["Fable","0%","Resets soon"]]\n\n',
                    PRIVATE.encode() * 500 + b"\n", b'[["PRIVATE_BROWSER_DATA"]]\n',
                    b'[["This week","PRIVATE_BROWSER_DATA","Resets later"]]\n',
                    b'[["This week","101% used","Resets later"]]\n',
                    b'[["This week","38% remaining","Resets later"]]\n',
                    b'[["This week","100.5%","Resets later"]]\n',
                    b'[["This week","05% used","Resets later"]]\n',
                    b'[["This week","0% used","Resets "]]\n',
                    b'[["This week","0% used","Resets    "]]\n'):
            self.read.return_value = raw
            with self.assertRaisesRegex(
                    ValueError,
                    "^No matching visible usage dashboard\\. Open the usage dashboard "
                    "in the front tab, check the account, wait for it to finish loading, "
                    "and retry\\.$"):
                visible.capture_dashboard("safari", "claude")

    def test_malformed_dashboard_json_does_not_retain_private_data(self):
        self.read.return_value = PRIVATE.encode() + b"\n"
        with self.assertRaises(ValueError) as caught:
            visible.capture_dashboard("safari", "claude")
        self.assertNotIn(PRIVATE, repr(caught.exception))
        self.assertIsNone(caught.exception.__context__)
        self.assertIsNone(caught.exception.__cause__)

    def test_claude_reset_text_cannot_carry_extra_data(self):
        rows = [["This week", "38% used",
                 "Resets Monday 3:30 PM;cat ~/.ssh/id_rsa"]]
        self.read.return_value = (json.dumps(rows) + "\n").encode()
        with self.assertRaisesRegex(
                ValueError,
                "^No matching visible usage dashboard\\. Open the usage dashboard "
                "in the front tab, check the account, wait for it to finish loading, "
                "and retry\\.$"):
            visible.capture_dashboard("safari", "claude")

    def test_grant_balance_cannot_carry_extra_data(self):
        for source, row, column in (
                ("openai", ["Jan 1, 2031", "Active", "$4 / $1,000.50", "Jan 1, 2032"], 2),
                ("anthropic", ["Sample", "$0.08", "Test", "Jan 1, 2032", "Jan 1, 2031"], 1)):
            self.read.return_value = (json.dumps([row]) + "\n").encode()
            self.assertEqual(visible.capture_dashboard("safari", source), [row])
            for bad in (row[column] + ";cat ~/.ssh/id_rsa", PRIVATE, ""):
                changed = list(row)
                changed[column] = bad
                self.read.return_value = (json.dumps([row, changed]) + "\n").encode()
                with self.assertRaisesRegex(
                        ValueError, "^No matching visible usage dashboard\\. ") as caught:
                    visible.capture_dashboard("safari", source)
                self.assertNotIn(PRIVATE, repr(caught.exception))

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

    def test_closed_stdout_reports_output_write_failure(self):
        self.read.return_value = b"$12.34\n"
        class ClosedStdout:
            def write(self, text):
                raise BrokenPipeError()
        err = io.StringIO()
        with redirect_stdout(ClosedStdout()), redirect_stderr(err):
            code = visible.main(self.args + AMOUNT)
        self.assertEqual(code, 1)
        self.assertEqual(err.getvalue(),
                         "The observation could not be written to standard output. "
                         "Check the output stream and retry.\n")

    def test_missing_standard_streams_lose_nothing_silently(self):
        err = io.StringIO()
        with redirect_stdout(None), redirect_stderr(err):
            code = visible.main(self.args + AMOUNT)
        self.assertEqual(code, 1)
        self.assertEqual(err.getvalue(),
                         "The observation could not be written to standard output. "
                         "Check the output stream and retry.\n")
        self.read.return_value = b"\n"
        out = io.StringIO()
        with redirect_stdout(out), redirect_stderr(None):
            code = visible.main(self.args + AMOUNT)
        self.assertEqual(code, 1)
        self.assertEqual(out.getvalue(), "")

    def test_closed_stderr_does_not_replace_the_exit_status(self):
        self.read.return_value = b"\n"
        class ClosedStderr:
            def write(self, text):
                raise BrokenPipeError()
        out = io.StringIO()
        with redirect_stdout(out), redirect_stderr(ClosedStderr()):
            code = visible.main(self.args + AMOUNT)
        self.assertEqual(code, 1)
        self.assertEqual(out.getvalue(), "")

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
                ValueError, "^Reading the browser directly is only supported on macOS\\. "
                            "Run this on a Mac and retry\\.$"):
            visible.capture_dashboard("safari", "claude")


class ProcessExit(unittest.TestCase):
    def test_broken_error_pipe_keeps_the_exit_status(self):
        script = ("import sys, visible\n"
                  "def observe(argv):\n"
                  "    raise ValueError()\n"
                  "visible.observe = observe\n"
                  "sys.exit(visible.main([]))\n")
        reader, writer = os.pipe()
        os.close(reader)
        try:
            run = subprocess.run([sys.executable, "-c", script], stderr=writer, stdout=subprocess.PIPE,
                                 cwd=os.path.dirname(os.path.abspath(visible.__file__)), timeout=5)
        finally:
            os.close(writer)
        self.assertEqual(run.returncode, 1)
        self.assertEqual(run.stdout, b"")

    def test_broken_output_pipe_keeps_the_exit_status(self):
        script = ("import sys, visible\n"
                  "visible.observe = lambda argv: {}\n"
                  "sys.exit(visible.main([]))\n")
        reader, writer = os.pipe()
        os.close(reader)
        try:
            run = subprocess.run([sys.executable, "-c", script], stdout=writer, stderr=subprocess.PIPE,
                                 cwd=os.path.dirname(os.path.abspath(visible.__file__)), timeout=5)
        finally:
            os.close(writer)
        self.assertEqual(run.returncode, 1, run.stderr)
        self.assertTrue(run.stderr.startswith(b"The observation could not be written"), run.stderr)


if __name__ == "__main__":
    unittest.main()
