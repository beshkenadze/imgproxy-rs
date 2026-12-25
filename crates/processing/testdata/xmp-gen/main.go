// Writes the output of Go stripXMP for every <src>/*.xmp to <dst>/<name>.stripped.
//
// Usage: go run . <src> <dst>
package main

import (
	"bytes"
	"fmt"
	"os"
	"path/filepath"
	"strings"

	"github.com/trimmer-io/go-xmp/xmp"
)

// The body of stripXMP in imgproxy v4.0.28 processing/strip_metadata.go,
// with the packet as the argument instead of the image.
func stripXMP(xmpData []byte) []byte {
	if len(xmpData) == 0 {
		return nil
	}
	xmpDoc, err := xmp.Read(bytes.NewReader(xmpData))
	if err != nil {
		return nil
	}
	namespaces := xmpDoc.Namespaces()
	filteredNs := namespaces[:0]
	for _, ns := range namespaces {
		if ns.Name == "dc" || ns.Name == "xmpRights" || ns.Name == "cc" {
			filteredNs = append(filteredNs, ns)
		}
	}
	xmpDoc.FilterNamespaces(filteredNs)
	nodes := xmpDoc.Nodes()
	for _, n := range nodes {
		if n.Name() == "dc" {
			filteredNodes := n.Nodes[:0]
			for _, nn := range n.Nodes {
				name := nn.Name()
				if name == "rights" || name == "contributor" || name == "creator" || name == "publisher" {
					filteredNodes = append(filteredNodes, nn)
				}
			}
			n.Nodes = filteredNodes
			filteredAttrs := n.Attr[:0]
			for _, a := range n.Attr {
				name := a.Name.Local
				if name == "dc:rights" || name == "dc:contributor" || name == "dc:creator" || name == "dc:publisher" {
					filteredAttrs = append(filteredAttrs, a)
				}
			}
			n.Attr = filteredAttrs
		}
	}
	if len(xmpDoc.Nodes()) == 0 {
		return nil
	}
	xmpData, err = xmp.Marshal(xmpDoc)
	if err != nil {
		return nil
	}
	return xmpData
}

// go-xmp iterates over maps, so for some packets the output is random:
// this is the most frequent one.
func usualOutput(data []byte) (output string, variants int) {
	counts := make(map[string]int)
	for range 200 {
		counts[string(stripXMP(data))]++
	}
	for s, n := range counts {
		if n > counts[output] || (n == counts[output] && s < output) {
			output = s
		}
	}
	return output, len(counts)
}

func main() {
	src, dst := os.Args[1], os.Args[2]

	files, err := filepath.Glob(filepath.Join(src, "*.xmp"))
	if err != nil {
		panic(err)
	}

	for _, f := range files {
		data, err := os.ReadFile(f)
		if err != nil {
			panic(err)
		}

		name := strings.TrimSuffix(filepath.Base(f), ".xmp")
		output, variants := usualOutput(data)
		if variants > 1 {
			fmt.Printf("%s: Go has %d different outputs\n", name, variants)
		}

		if err := os.WriteFile(filepath.Join(dst, name+".stripped"), []byte(output), 0o644); err != nil {
			panic(err)
		}
	}
	fmt.Printf("%d packets\n", len(files))
}
