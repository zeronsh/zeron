// Precompute only known, pinned gallery programs. No imported document can run JS.
const vm = require("node:vm");
const {createHash} = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");
const scenes = {};
const hashes = fs.readFileSync(path.join(__dirname, "scripts.sha256"), "utf8");
for (const line of hashes.trim().split("\n")) {
  const [hash, file] = line.split(/\s+/);
  const source = fs.readFileSync(path.join(process.argv[2], file), "utf8");
  if (createHash("sha256").update(source).digest("hex") !== hash)
    throw new Error("Unrecognized program: " + file);
  const input = {};
  for (const [, name, kind, literal] of source.matchAll(/@input (\w+): (\w+).* = (.+)/g)) {
    input[name] = kind === "color" ? literal.trim() : JSON.parse(literal);
  }
  const options = { width: 720, height: 420, input };
  const js = "let seed=17;Math.random=()=>((seed=Math.imul(seed,1664525)+1013904223>>>0)/4294967296);"+
    "const "+process.argv[3]+"="+JSON.stringify(options)+";JSON.stringify((function(){\n"+source+"\n})())";
  const result = vm.runInNewContext(js, {}, {timeout: 1500, contextCodeGeneration: {strings:false,wasm:false}});
  scenes[file] = [{type:"frame",name:file.slice(0,-3),layout:"none",clip:true,
    width:options.width,height:options.height,children:JSON.parse(result)}];
}
process.stdout.write(JSON.stringify(scenes));
