#!/usr/bin/env python3
"""Fictional sessions for the GUI's screenshots: run demo.py first, then this adds sessions
with images and long tool output to the same two machines.

    scripts/screenshots/demo.py DIR target/debug/sessift
    scripts/screenshots/gui_demo.py DIR
"""

import base64
import json
import os
import sys
import time
import uuid
from datetime import datetime, timezone

from playwright.sync_api import sync_playwright

ROOT = sys.argv[1]
NOW = time.time()


def iso(t):
    return datetime.fromtimestamp(t, timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.%f")[:-3] + "Z"


def uid(seed):
    return str(uuid.uuid5(uuid.NAMESPACE_URL, "sessift-gui-demo/" + seed))


DASHBOARD = """<html><body style="margin:0;background:#11161d;font:14px -apple-system,sans-serif;color:#c9d1d9">
<div style="padding:16px 20px">
<div style="font-size:15px;color:#e6edf3;margin-bottom:4px">checkout-api · p99 延迟</div>
<div style="color:#7d8590;font-size:12px;margin-bottom:10px">最近 3 小时 · 每分钟</div>
<svg width="680" height="220" viewBox="0 0 680 220">
<g stroke="#2a313c">%s</g>
<polyline fill="none" stroke="#58a6ff" stroke-width="2" points="%s"/>
<polyline fill="none" stroke="#f0883e" stroke-width="2" stroke-dasharray="5 4" points="0,78 680,78"/>
<text x="600" y="70" fill="#f0883e" font-size="12">SLO 5s</text>
<g fill="#7d8590" font-size="11">%s</g>
</svg></div></body></html>"""


def dashboard_html():
    grid = "".join(f'<line x1="0" y1="{y}" x2="680" y2="{y}"/>' for y in range(20, 220, 40))
    pts = []
    for i in range(0, 681, 8):
        base = 150 - (i / 680) * 10
        spike = 115 * max(0.0, 1 - abs(i - 470) / 140) if i > 360 else 0
        wiggle = ((i * 37) % 23) - 11
        pts.append(f"{i},{max(12, base - spike + wiggle):.0f}")
    labels = "".join(f'<text x="{x}" y="215">{t}</text>' for x, t in
                     [(0, "16:00"), (220, "17:00"), (440, "18:00"), (640, "19:00")])
    return DASHBOARD % (grid, " ".join(pts), labels)


CHECKOUT = """<html><body style="margin:0;background:#f6f7f9;font:15px -apple-system,sans-serif;color:#1f2328">
<div style="background:#fff;border-bottom:1px solid #e5e7eb;padding:14px 24px;font-weight:600">小店 · 结算</div>
<div style="max-width:560px;margin:28px auto;background:#fff;border:1px solid #e5e7eb;border-radius:10px;padding:22px">
<div style="background:#fff1f0;border:1px solid #ffccc7;color:#a8071a;border-radius:6px;padding:10px 12px;margin-bottom:16px">
服务繁忙，请稍后重试（502）</div>
<div style="display:flex;justify-content:space-between;margin:8px 0">咖啡豆 · 中烘 ×2<span>¥136.00</span></div>
<div style="display:flex;justify-content:space-between;margin:8px 0">滤纸 ×1<span>¥18.00</span></div>
<div style="border-top:1px solid #eee;margin-top:12px;padding-top:12px;display:flex;justify-content:space-between;font-weight:600">合计<span>¥154.00</span></div>
<div style="margin-top:18px;background:#1f6feb;color:#fff;text-align:center;border-radius:6px;padding:10px">提交订单</div>
</div></body></html>"""

MOCKUP = """<html><body style="margin:0;background:#fff;font:14px -apple-system,sans-serif;color:#222">
<div style="display:flex;height:100%%">
<div style="width:150px;background:#f3f4f6;padding:16px;line-height:2">概览<br><b>订单</b><br>商品<br>设置</div>
<div style="flex:1;padding:18px">
<div style="font-size:18px;font-weight:600;margin-bottom:12px">订单</div>
%s
</div></div></body></html>"""


def mockup_html():
    rows = "".join(
        f'<div style="display:flex;gap:24px;padding:9px 0;border-bottom:1px solid #eee">'
        f'<span style="width:90px">#{1040 + i}</span><span style="width:120px">{who}</span>'
        f'<span style="width:80px;color:{c}">{s}</span><span>¥{amt}</span></div>'
        for i, (who, s, c, amt) in enumerate([
            ("王小明", "已支付", "#1a7f37", "154.00"), ("李华", "待发货", "#9a6700", "89.50"),
            ("陈一", "已退款", "#cf222e", "42.00"), ("赵六", "已支付", "#1a7f37", "310.00")]))
    return MOCKUP % rows


def render():
    shots = {}
    with sync_playwright() as p:
        browser = p.chromium.launch()
        for name, html, size in [
            ("dashboard", dashboard_html(), (720, 300)),
            ("checkout", CHECKOUT, (760, 420)),
            ("mockup", mockup_html(), (640, 300)),
        ]:
            page = browser.new_page(viewport={"width": size[0], "height": size[1]}, device_scale_factor=2)
            page.set_content(html)
            shots[name] = base64.b64encode(page.screenshot(type="png")).decode()
        browser.close()
    return shots


HANDLER = "\n".join(
    f"{i + 1:>5}\t{line}" for i, line in enumerate(
        ["package checkout", "", "import (", '\t"context"', '\t"net/http"', '\t"time"', ")", ""]
        + [f"// step {k}: validate, reserve stock, charge, confirm" if k % 9 == 0 else
           f"\tif err := s.step{k}(ctx, order); err != nil {{ return wrap(err, \"step{k}\") }}"
           for k in range(1, 140)]
        + ["", "func (s *Service) reserve(ctx context.Context, o *Order) error {",
           "\tctx, cancel := context.WithTimeout(ctx, 8*time.Second)", "\tdefer cancel()",
           "\treturn s.inventory.Reserve(ctx, o.Items)", "}"]))

LOGS = "\n".join(
    f"2026-12-09T18:{m:02d}:{s:02d}Z {lvl} checkout-api pod=checkout-7f9c{(m * 7 + s) % 5} "
    + ("upstream timed out (110: Operation timed out) while reading response header from upstream"
       if lvl == "ERROR" else f"POST /checkout 200 {180 + (m * 13 + s) % 900}ms")
    for m in range(0, 40) for s in (5, 25, 45)
    for lvl in (["ERROR"] if (m * 3 + s) % 7 == 0 and m > 18 else ["INFO"]))

TEST_FAIL = """--- FAIL: TestReserveTimeout (8.01s)
    handler_test.go:88: reserve took 8.0s, want under 2s
    handler_test.go:91: inventory call was not cached
FAIL
FAIL\tshop-api/services/checkout\t8.214s
ok  \tshop-api/services/inventory\t0.412s
ok  \tshop-api/internal/cache\t0.133s"""


def claude_session(home, shots):
    sid = uid("claude/checkout")
    cwd = "/Users/alice/work/shop-api"
    tid = lambda k: "toolu_" + uid(f"{sid}/{k}")[:12]
    turns = [
        ("u", [{"type": "text", "text": "[Image #1] 这是压测时的监控截图，p99 在 18:00 左右开始升高，超过了 SLO。帮我查一下原因"},
               {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": shots["dashboard"]}}]),
        ("a", "18:00 之后 p99 从 2 秒左右涨到接近 8 秒，像是某个依赖开始超时。我先看配置、结算服务的代码和那段时间的日志。"),
        ("call", "Grep", {"pattern": "timeout", "path": "deploy/", "output_mode": "content"}, 1),
        ("call", "Read", {"file_path": cwd + "/services/checkout/handler.go"}, 2),
        ("call", "Bash", {"command": "kubectl logs deploy/checkout-api --since=3h | tail -n 200", "description": "最近 3 小时的日志"}, 3),
        ("result", "deploy/nginx.conf:12:    proxy_read_timeout 5s;\ndeploy/nginx.conf:13:    proxy_connect_timeout 2s;\ndeploy/values.yaml:41:  inventoryTimeout: 8s", 1),
        ("result", HANDLER, 2),
        ("result", LOGS, 3),
        ("a", "原因找到了：\n\n| 位置 | 超时 |\n|---|---|\n| 网关 `proxy_read_timeout` | **5 秒** |\n| 结算服务调库存 `reserve` | 8 秒 |\n\n库存服务在高峰期变慢，结算服务最多等 8 秒，但网关 5 秒就断开了，于是用户看到 502。\n\n建议：\n\n1. 给库存查询加一层缓存，把 `reserve` 压到 2 秒以内\n2. 把结算服务里的超时改成 3 秒，比网关短，失败时返回可重试的错误\n\n```go\nctx, cancel := context.WithTimeout(ctx, 3*time.Second)\n```"),
        ("u", "按这个改，改完跑一下测试，再在浏览器里看看结算页"),
        ("call", "Edit", {"file_path": cwd + "/services/checkout/handler.go", "old_string": "context.WithTimeout(ctx, 8*time.Second)", "new_string": "context.WithTimeout(ctx, 3*time.Second)"}, 4),
        ("result", "The file " + cwd + "/services/checkout/handler.go has been updated.", 4),
        ("call", "Bash", {"command": "go test ./services/...", "description": "跑测试"}, 5),
        ("result", "Error: Exit code 1\n" + TEST_FAIL, 5),
        ("a", "超时改好了，但缓存还没加，`TestReserveTimeout` 仍然失败（库存调用要 8 秒）。先看一下页面现在的样子。"),
        ("call", "mcp__browser__screenshot", {"url": "http://localhost:8080/checkout"}, 6),
        ("result", [{"type": "text", "text": "Screenshot of http://localhost:8080/checkout (1520×840)"},
                    {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": shots["checkout"]}}], 6),
        ("a", "页面上还是 502 的提示。下一步给库存查询加缓存，加完再跑一遍测试和压测。"),
        ("r", "目标是消除结算接口高峰期的 502：结算服务调库存的超时已从 8 秒改成 3 秒，测试 TestReserveTimeout 仍失败。下一步：给库存查询加缓存，再跑测试和压测。"),
    ]
    path = os.path.join(home, ".claude/projects", cwd.replace("/", "-"), sid + ".jsonl")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    out, parent = [], None
    t0 = NOW - 9 * 60 - len(turns) * 25
    for i, turn in enumerate(turns):
        u = uid(f"{sid}/{i}")
        base = {"parentUuid": parent, "isSidechain": False, "userType": "external", "cwd": cwd,
                "sessionId": sid, "version": "2.1.314", "gitBranch": "main", "uuid": u,
                "timestamp": iso(t0 + i * 25)}
        kind = turn[0]
        if kind == "u":
            base.update(type="user", origin={"kind": "human"}, message={"role": "user", "content": turn[1]})
        elif kind == "a":
            base.update(type="assistant", message={"role": "assistant", "model": "claude-opus-5-5",
                                                   "content": [{"type": "text", "text": turn[1]}]})
        elif kind == "call":
            _, name, args, k = turn
            base.update(type="assistant", message={"role": "assistant", "model": "claude-opus-5-5",
                        "content": [{"type": "tool_use", "id": tid(k), "name": name, "input": args}]})
        elif kind == "result":
            _, output, k = turn
            base.update(type="user", message={"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": tid(k), "content": output}]})
        elif kind == "r":
            base.update(type="system", subtype="away_summary", content=turn[1])
        out.append(json.dumps(base, ensure_ascii=False))
        parent = u
    out.append(json.dumps({"type": "ai-title", "aiTitle": "结算接口高峰期 502：超时与缓存", "sessionId": sid},
                          ensure_ascii=False))
    open(path, "w").write("\n".join(out) + "\n")


def codex_session(home, shots):
    sid = "019d" + uid("codex/orders")[4:]
    cwd = "/home/alice/src/admin-web"
    t0 = NOW - 52 * 60
    day = datetime.fromtimestamp(t0, timezone.utc)
    path = os.path.join(home, ".codex/sessions", day.strftime("%Y/%m/%d"),
                        f"rollout-{day.strftime('%Y-%m-%dT%H-%M-%S')}-{sid}.jsonl")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    items = [
        {"type": "message", "role": "user", "content": [
            {"type": "input_text", "text": "照这张设计稿实现订单列表页，状态用不同颜色"},
            {"type": "input_image", "image_url": "data:image/png;base64," + shots["mockup"]}]},
        {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text":
            "好的：左侧导航，右侧表格，四列是订单号、客户、状态、金额。状态颜色：已支付绿色、待发货黄色、已退款红色。"}]},
        {"type": "function_call", "name": "exec_command", "call_id": "call_orders1",
         "arguments": json.dumps({"cmd": "ls src/pages && cat src/pages/Orders.tsx"})},
        {"type": "function_call_output", "call_id": "call_orders1",
         "output": "Dashboard.tsx\nOrders.tsx\nProducts.tsx\nexport default function Orders() {\n  return <div>TODO</div>\n}"},
        {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text":
            "已实现 `Orders.tsx`：\n\n- 表格用现有的 `DataTable` 组件\n- 状态映射到 `Badge` 的三种颜色\n- 金额右对齐，保留两位小数"}]},
    ]
    out = [{"timestamp": iso(t0), "type": "session_meta", "payload": {
        "id": sid, "session_id": sid, "timestamp": iso(t0), "cwd": cwd,
        "originator": "codex_cli_rs", "cli_version": "0.164.0", "source": "cli"}}]
    out += [{"timestamp": iso(t0 + 30 * i), "type": "response_item", "payload": p} for i, p in enumerate(items)]
    open(path, "w").write("\n".join(json.dumps(x, ensure_ascii=False) for x in out) + "\n")
    with open(os.path.join(home, ".codex/session_index.jsonl"), "a") as names:
        names.write(json.dumps({"id": sid, "thread_name": "订单列表页（按设计稿）",
                                "updated_at": iso(t0 + 120)}, ensure_ascii=False) + "\n")


shots = render()
claude_session(os.path.join(ROOT, "local", "home"), shots)
codex_session(os.path.join(ROOT, "devbox", "home"), shots)
print("2 sessions with images")
