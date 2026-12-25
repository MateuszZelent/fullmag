"""Independent reference calculations for the RKKY verification dossier.
Requires Python 3, NumPy and SciPy. Does not import or run Fullmag.
Pass a NEW output directory as the sole positional argument.
"""
from pathlib import Path
import math as m
import sys, csv, json
import numpy as np
from scipy.linalg import eigvalsh_tridiagonal

MU0 = 4e-7*m.pi
EV = 1.602176634e-19
def write_csv(out,name,rows):
    with (out / name).open("w",encoding="utf-8",newline="") as f:
        w=csv.DictWriter(f, fieldnames=list(rows[0]))
        w.writeheader()
        w.writerows(rows)

def angular(out):
    def energy(x, j1, j2):
        c=m.cos(x)
        return -j1*c-j2*c*c
    cases={"AF":(-0.5,0), "FM":(0.5,0), "ortogonal":(0,-0.2),
           "skos":(0.2,-0.2), "mieszany":(-0.5,-0.1), "zero":(0,0)}
    h=1e-4
    rows=[]
    worst=0.
    for name,p in cases.items():
        j1,j2=[a*1e-3 for a in p]
        for deg in [0,30,45,60,90,120,135,150,180]:
            x=m.radians(deg)
            s,c=m.sin(x),m.cos(x)
            m1,m2=np.array([1.,0.,0.]),np.array([c,s,0.])
            q=j1+2*j2*c
            e=energy(x,j1,j2)
            ms1,t1,ms2,t2=1.e6,2.e-9,8.e5,4.e-9
            b1=q*m2/(ms1*t1)
            b2=q*m1/(ms2*t2)
            tau1=np.cross(m1,b1)*ms1*t1
            tau2=np.cross(m2,b2)*ms2*t2
            fd=sum(w*energy(x+i*h,j1,j2) for w,i in ((1,-2),(-8,-1),(8,1),(-1,2)))/(12*h)
            assert abs(tau2[2]+fd)<2e-14 and np.linalg.norm(tau1+tau2)<2e-18
            worst=max(worst,abs(tau2[2]+fd))
            rows.append(dict(case=name,deg=deg,J1_Jm2=j1,J2_Jm2=j2,e_Jm2=e,
                       q_Jm2=q,B1x_T=b1[0],B1y_T=b1[1],B2x_T=b2[0],
                       tau2z_Jm2=tau2[2],d_e_dtheta_FD_Jm2=fd))
        ep,eo,ea=[energy(x,j1,j2) for x in (0,m.pi/2,m.pi)]
        assert abs(0.5*(ea-ep)-j1)<1e-17 and abs(eo-0.5*(ep+ea)-j2)<1e-17
    write_csv(out,"katy.csv",rows)
    return dict(rows=len(rows),max_abs_derivative_error_Jm2=worst)

def thin(out):
    b_sat=2*0.5e-3/(1e6*2e-9)
    rows=[]
    for b in (0,125,250,375,475,500,525,600):
        mx=min(1.,b*1e-3/b_sat)
        my=m.sqrt(max(0,1-mx**2))
        rows.append(dict(B_mT=b,m1x=mx,m2x=mx,m1y=my,m2y=-my,c=2*mx**2-1))
    write_csv(out,"cienkie.csv",rows)
    return dict(B_sat_T=b_sat,H_sat_Am=b_sat/MU0)

def thick(out):
    # Antisymmetric angular perturbation of a saturated SAF. One free end per half.
    a,k,j,js=1e-11,1e5,2e-3,1.
    h_ref=1+j*j/(a*k)
    rows=[]
    for dz_nm in (4.,2.,1.,.5,.25,.125,.0625):
        d=dz_nm*1e-9
        n=round(400e-9/d)
        u=a/(k*d*d)
        diag=np.full(n,2.*u)
        diag[0]=u-j/(k*d)
        diag[-1]=u
        off=np.full(n-1,-u)
        lmin=eigvalsh_tridiagonal(diag,off,select="i",select_range=(0,0))[0]
        hd=1.-lmin
        h_inf_d=1.+j*j/(k*(a+j*d))
        assert abs(hd-h_inf_d)<2e-9
        rows.append(dict(dz_nm=dz_nm,N_per_FM=n,h_discrete_400nm=hd,h_discrete_limit=h_inf_d,
                     h_continuum=h_ref,error_pct=100*(h_ref-hd)/h_ref))
    write_csv(out,"grube.csv",rows)
    return dict(h_ref=h_ref,H_ref_Am=2*k*h_ref/js,B_ref_T=2*k*h_ref*MU0/js)

def spacer(out):
    # Entirely synthetic coupling law. No material parameters are fitted here.
    t=np.array([.6,.8,1.,1.2])
    j=np.array([-.5,-.25,.25,.5])
    def law(d):
        if not (t[0]<=d<=t[-1]):
            raise ValueError("outside calibration range")
        return float(np.interp(d,t,j))*1e-3
    for d in (.5,1.3,float("nan")):
        try:
            law(d)
        except ValueError:
            continue
        raise AssertionError("extrapolation accepted")
    rows=[]
    for d in (.6,.7,.8,.85,.9,.95,1.,1.1,1.2):
        for nz in (1,2,4,8):
            # External z field on axis of a perpendicular 20 x 20 x 2 nm uniform source,
            # measured in the center of a 2 nm high receiver, at a surface gap d (nm).
            def facet(z):
                return m.atan2(100.,z*m.sqrt(200.+z*z))/m.pi
            rows.append(dict(gap_nm=d,subdivisions_NM=nz,dz_NM_nm=d/nz,J1_artificial_Jm2=law(d),
                       e_AP_minus_P_constant_Jm2=-1e-3,e_AP_minus_P_table_Jm2=2*law(d),
                       H_cross_z_over_Ms_point=facet(d+1)-facet(d+3)))
    assert abs(law(.9))<1e-17
    write_csv(out,"przekladka.csv",rows)
    return dict(artificial_zero_nm=.9, rows=len(rows))

def quantum(out):
    # Explicit, finite, one-orbital test chain. Energies in eV, area in m^2.
    area=(0.3e-9)**2
    mu,kt=.3,.05
    sz=np.diag([1.,-1.])
    sx=np.array([[0.,1.],[1.,0.]])
    def omega(n,theta,delta=.3,rotation=0.,cut=False,profile=False):
        bond=np.full(n+1,-1.)
        if cut:
            bond[0]=0.
        h=np.kron(np.diag(bond,1)+np.diag(bond,-1),np.eye(2))
        for i,angle in ((0,rotation),(n+1,rotation+theta)):
            block=slice(2*i,2*i+2)
            h[block,block]-=delta*(m.cos(angle)*sz+m.sin(angle)*sx)
        if profile:
            levels,v=np.linalg.eigh(h)
            occ=np.exp(-np.logaddexp(0.,(levels-mu)/kt))
            rho=(v*occ)@v.T
            blocks=[rho[2*k:2*k+2,2*k:2*k+2] for k in range(n+2)]
            observables=np.array([[np.trace(b),np.trace(b@sx),np.trace(b@sz)] for b in blocks])
            assert abs(observables[:,0].sum()-occ.sum())<1.e-11
            assert np.all(np.linalg.norm(observables[:,1:],axis=1)<=observables[:,0]+1e-12)
            return observables
        levels=np.linalg.eigvalsh(h)
        return -kt*np.logaddexp(0.,(mu-levels)/kt).sum()
    rows=[]; profiles=[]; worst=0.
    for n in range(1,17):
        ep,eo,ea=[omega(n,x) for x in (0,m.pi/2,m.pi)]
        j1=(ea-ep)/2
        j2=eo-(ea+ep)/2
        residual=max(abs(omega(n,x)-(eo-j1*m.cos(x)-j2*m.cos(x)**2))
                     for x in (m.pi/6,m.pi/3,2*m.pi/3,5*m.pi/6))
        assert abs(omega(n,0,0)-omega(n,m.pi,0))<1e-12
        assert abs(omega(n,0,cut=True)-omega(n,m.pi,cut=True))<1e-12
        assert abs(omega(n,.77)-omega(n,.77,rotation=.82))<1e-12
        theta=m.pi/3
        moments=omega(n,theta,profile=True)
        for site,(charge,px,pz) in enumerate(moments):
            profiles.append(dict(n_NM=n,site=site,role='FM1' if site==0 else 'FM2' if site==n+1 else 'NM',
                             angle_deg=60,occupation=charge,pauli_x=px,pauli_z=pz))
        torque=.3*(m.cos(theta)*moments[-1,1]-m.sin(theta)*moments[-1,2])
        step=1e-4
        torque_fd=-(omega(n,theta+step)-omega(n,theta-step))/(2*step)
        worst=max(worst,abs(torque-torque_fd))
        assert abs(torque-torque_fd)<1e-8
        assert abs(torque+.3*moments[0,1])<1e-12
        assert np.max(np.abs(omega(n,theta,delta=0,profile=True)[:,1:]))<1e-12
        rows.append(dict(n_NM=n,J1_Jm2=j1*EV/area,J2_Jm2=j2*EV/area,
                  residual_max_Jm2=residual*EV/area,omega_P_eV=ep,omega_90_eV=eo,omega_AP_eV=ea,
                  torque_60_eV=torque,torque_60_FD_eV=torque_fd))
    assert min(r['J1_Jm2'] for r in rows)<0<max(r['J1_Jm2'] for r in rows)
    write_csv(out,"lancuch_TB.csv",rows)
    write_csv(out,"profil_NM.csv",profiles)
    return dict(chain_cases=len(rows),sites=len(profiles),max_abs_torque_error_eV=worst,
                meaning="synthetic 1D chain, not a material fit")

def main(out):
    out.mkdir(parents=True,exist_ok=False)
    report={f.__name__:f(out) for f in (angular,thin,thick,spacer,quantum)}
    (out/"wyniki.json").write_text(json.dumps(report,indent=2)+"\n",encoding="utf-8")
    print(json.dumps(report,indent=2))
if __name__=="__main__":
    if len(sys.argv)!=2 or not __debug__:
        raise SystemExit("Use python referencje.py NEW_DIRECTORY with assertions enabled")
    main(Path(sys.argv[1]))
