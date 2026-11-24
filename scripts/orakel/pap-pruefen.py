"""Independent interpreter of the official BMF PAP XML pseudocode (Java BigDecimal semantics).
Usage: python3 -I paporacle.py <Lohnsteuer2026.xml> < inputs.jsonl > outputs.jsonl"""
import sys, json, re, decimal
import xml.etree.ElementTree as ET
from decimal import Decimal, localcontext, ROUND_DOWN, ROUND_UP

CTX = decimal.Context(prec=80)

class BD:
    __slots__ = ("v",)
    def __init__(self, v): self.v = Decimal(v) if not isinstance(v, Decimal) else v
    def add(self, o): return BD(CTX.add(self.v, o.v))
    def subtract(self, o): return BD(CTX.subtract(self.v, o.v))
    def multiply(self, o): return BD(CTX.multiply(self.v, o.v))
    def divide(self, o, scale=None, mode=None):
        if scale is None:
            c = decimal.Context(prec=80, traps=[decimal.Inexact])
            return BD(c.divide(self.v, o.v))  # Java: ArithmeticException if non-terminating
        q = CTX.divide(self.v, o.v)
        return BD(q.quantize(Decimal(1).scaleb(-scale), rounding=mode, context=CTX))
    def setScale(self, scale, mode):
        return BD(self.v.quantize(Decimal(1).scaleb(-scale), rounding=mode, context=CTX))
    def compareTo(self, o): return (self.v > o.v) - (self.v < o.v)
    def longValue(self): return int(self.v)
    def __repr__(self): return str(self.v)

def vo(x):
    if isinstance(x, float): return BD(Decimal(repr(x)))
    return BD(Decimal(x))

def tr(expr):
    e = expr.replace("BigDecimal.ROUND_DOWN", "ROUND_DOWN").replace("BigDecimal.ROUND_UP", "ROUND_UP")
    e = e.replace("BigDecimal.ZERO", "BD(0)").replace("BigDecimal.ONE", "BD(1)").replace("BigDecimal.valueOf", "vo")
    e = e.replace("&&", " and ").replace("||", " or ")
    e = e.replace("{", "[").replace("}", "]")
    return e.strip()

class Pap:
    def __init__(self, xml):
        root = ET.parse(xml).getroot()
        self.vars = root.find("VARIABLES")
        self.consts = root.find("CONSTANTS")
        if self.consts is None: self.consts = self.vars.find("CONSTANTS")
        self.methods = {m.get("name"): m for m in root.iter("METHOD")}
        self.main = root.find(".//MAIN")
        self.types = {}
    def run(self, inputs):
        ns = {"BD": BD, "vo": vo, "ROUND_DOWN": ROUND_DOWN, "ROUND_UP": ROUND_UP}
        for tag in ("INPUT", "OUTPUT", "INTERNAL"):
            for v in self.vars.iter(tag):
                t = v.get("type"); d = v.get("default")
                if t == "BigDecimal": ns[v.get("name")] = eval(tr(d), ns) if d else BD(0)
                elif t == "double": ns[v.get("name")] = float(d) if d else 0.0
                else: ns[v.get("name")] = int(d) if d else 0
                self.types[v.get("name")] = t
        for c in self.consts.iter("CONSTANT"):
            ns[c.get("name")] = eval(tr(c.get("value")), ns)
        for k, val in inputs.items():
            t = self.types[k]
            ns[k] = BD(Decimal(str(val))) if t == "BigDecimal" else (float(val) if t == "double" else int(val))
        self.ns = ns
        self.block(self.main)
        return ns
    def block(self, el):
        for s in el:
            if s.tag == "EVAL":
                lhs, rhs = s.get("exec").split("=", 1)
                lhs = lhs.strip(); val = eval(tr(rhs), self.ns)
                t = self.types.get(lhs)
                if t == "int": val = int(val)
                if t == "double" and not isinstance(val, float): val = float(val)
                if t == "BigDecimal" and not isinstance(val, BD): val = BD(Decimal(val))
                self.ns[lhs] = val
            elif s.tag == "EXECUTE":
                self.block(self.methods[s.get("method")])
            elif s.tag == "IF":
                if eval(tr(s.get("expr")), self.ns):
                    t = s.find("THEN"); t is not None and self.block(t)
                else:
                    e = s.find("ELSE"); e is not None and self.block(e)

if __name__ == "__main__":
    pap = Pap(sys.argv[1])
    for line in sys.stdin:
        if not line.strip(): continue
        inp = json.loads(line)
        try:
            ns = pap.run(inp)
            out = {k: str(ns[k].v) for k in ("LSTLZZ", "SOLZLZZ", "BK", "STS", "SOLZS", "BKS")}
        except Exception as ex:
            out = {"error": repr(ex)}
        print(json.dumps(out))
