// SPDX-License-Identifier: Apache-2.0 OR MIT
//
// Runs GVE-Leiden on a raw CSR and writes its partitions: its own main.cxx prints a
// modularity and keeps the communities. Built by build.sh against the pinned source.
//
//   leiden GRAPH OUT REPETITIONS THREADS RESOLUTION
//
// GRAPH holds offsets.u64, targets.u32 and maybe weights.f64. Repetition I goes to OUT.I,
// one u32 per node, and prints a line of JSON. The options are the defaults of
// LeidenOptions, the weights f32 as in its main.sh.
#include <cstdint>
#include <cstdio>
#include <fstream>
#include <iostream>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>
#include "inc/main.hxx"

template <class T>
std::vector<T> read(const std::string& path, bool needed) {
  std::ifstream f(path, std::ios::binary | std::ios::ate);
  if (!f && !needed) return {};
  if (!f) throw std::runtime_error("cannot read " + path);
  std::vector<T> x(size_t(f.tellg()) / sizeof(T));
  f.seekg(0);
  f.read(reinterpret_cast<char*>(x.data()), std::streamsize(x.size() * sizeof(T)));
  if (!f) throw std::runtime_error("cannot read " + path);
  return x;
}

int main(int argc, char** argv) {
  if (argc != 6) {
    std::cerr << "leiden GRAPH OUT REPETITIONS THREADS RESOLUTION\n";
    return 2;
  }
  const std::string graph = argv[1], out = argv[2];
  omp_set_num_threads(std::stoi(argv[4]));
  DiGraph<uint32_t, None, float> x;
  {
    const auto offsets = read<uint64_t>(graph + "/offsets.u64", true);
    const auto targets = read<uint32_t>(graph + "/targets.u32", true);
    const auto weights = read<double>(graph + "/weights.f64", false);
    const auto n = uint32_t(offsets.size() - 1);
    x.respan(n);
    for (uint32_t u = 0; u < n; ++u) {
      x.addVertex(u);
      x.reserveEdges(u, offsets[u + 1] - offsets[u]);
      for (auto i = offsets[u]; i < offsets[u + 1]; ++i)
        x.addEdge(u, targets[i], weights.empty() ? 1.0f : float(weights[i]));
    }
  }
  updateOmpU(x);
  LeidenOptions options;
  options.resolution = std::stod(argv[5]);
  for (int i = 0; i < std::stoi(argv[3]); ++i) {
    const auto a = leidenStaticOmp(x, options);
    std::ofstream f(out + "." + std::to_string(i), std::ios::binary);
    f.write(reinterpret_cast<const char*>(a.membership.data()),
            std::streamsize(a.membership.size() * sizeof(uint32_t)));
    if (!f.flush()) throw std::runtime_error("cannot write " + out);
    std::printf("{\"seconds\": %.4f, \"passes\": %d}\n", a.time / 1000, int(a.passes));
  }
}
