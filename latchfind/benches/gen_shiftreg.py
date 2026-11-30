import sys
n=int(sys.argv[1])
print(".SUBCKT TOP CK VDD VSS")
print("XB1 CK ckb VDD VSS INV\nXB2 ckb cki VDD VSS INV")
for i in range(n):
    # each block: DFF + 2 inverters of data path; DFF data from previous block's q (shift register)
    d = "d0" if i==0 else f"q{i-1}"
    print(f"XF{i} {d} q{i} cki VDD VSS DFF")
    print(f"XA{i} q{i} a{i} VDD VSS INV")
    print(f"XN{i} a{i} q{i} y{i} VDD VSS NAND2")
print(".ENDS")
